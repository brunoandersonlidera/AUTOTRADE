//! SQLite: intenções, tentativas de envio, ordens, fills, reservas, lançamentos e cursores.
//!
//! - Modo WAL, `synchronous=FULL`, chaves estrangeiras ligadas e espera de 5 s por trava.
//! - Migrações versionadas em [`migracoes`](crate) (tabela `migracoes`).
//! - Decimais e instantes gravados como TEXT exato.
//! - Toda mudança de estado de intenção passa por [`EstadoOrdem::validar`] (domínio) numa
//!   transação `IMMEDIATE`; gatilhos no banco repetem as regras que não podem falhar: estado
//!   terminal não reabre, campos da intenção são imutáveis, no máximo uma tentativa de envio por
//!   intenção, fills e lançamentos só recebem inserções; reserva com valor e chaves imutáveis,
//!   que só muda enquanto `ATIVA` e nunca é apagada.
//! - Reserva (R5.D2): gravada com a intenção, convertida pelos fills e encerrada no desfecho, na
//!   mesma transação de cada um (ver [`NovaReserva`]). [`Banco::inserir_entrada_avaliada`]
//!   decide o risco dentro da transação da entrada.
//! - Nomes genéricos (SPEC-006): `venue` (corretora ou rede), `conta` e `id_externo` com
//!   `tipo_id_externo` (hoje só `client_order_id`).

mod migracoes;
mod texto;

use std::path::Path;
use std::time::Duration;

use autotrade_dominio::{
    Ambiente, ClientOrderId, DateTime, Decimal, DecisionId, ErroDominio, EstadoOrdem, Fill,
    Funding, Intencao, Lado, LadoOrdem, Mercado, NovaIntencao, Simbolo, TipoOrdem, Transicao, Utc,
};
use chrono::NaiveDate;
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};

/// `tipo_id_externo` das ordens de corretora.
pub const TIPO_CLIENT_ORDER_ID: &str = "client_order_id";

#[derive(Debug, thiserror::Error)]
pub enum ErroArmazenamento {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Dominio(#[from] ErroDominio),
    #[error("já gravado: {0}")]
    Duplicada(String),
    #[error("não encontrado: {0}")]
    NaoEncontrada(String),
    #[error("dado gravado inválido: {0}")]
    Corrompido(String),
    #[error("banco no esquema {banco}; este programa conhece até o {conhecida}")]
    EsquemaMaisNovo { banco: i64, conhecida: i64 },
    #[error("operação inválida: {0}")]
    Invalida(&'static str),
    /// Entrada recusada: o símbolo tem intenção com resultado desconhecido (R16).
    #[error("símbolo bloqueado para entradas: {0}")]
    SimboloBloqueado(String),
    /// Importação do Python recusada (nada foi gravado).
    #[error("importação recusada: {0}")]
    ImportacaoRecusada(String),
    /// Liberação de venda manual recusada (nada foi gravado).
    #[error("liberação recusada: {0}")]
    LiberacaoRecusada(String),
    /// Stop na corretora recusado (nada foi gravado, R8.D2).
    #[error("stop recusado: {0}")]
    StopRecusado(String),
}

type Res<T> = Result<T, ErroArmazenamento>;

/// Violação de UNIQUE/PRIMARY KEY vira `Duplicada`; o resto segue como erro do SQLite.
fn duplicada(e: rusqlite::Error, o_que: impl FnOnce() -> String) -> ErroArmazenamento {
    match &e {
        rusqlite::Error::SqliteFailure(f, _)
            if f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                || f.extended_code.get() == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY =>
        {
            ErroArmazenamento::Duplicada(o_que())
        }
        _ => ErroArmazenamento::Sqlite(e),
    }
}

/// Reserva criada junto com a intenção (R2 da SPEC-003), no ativo do orçamento.
///
/// Ciclo (R5.D2), sempre na mesma transação que o causa:
/// - cada fill converte a parte proporcional à quantidade executada:
///   `convertido = valor × executado / qtd da intenção` (nunca acima do valor);
/// - `PREENCHIDA` converte o restante (estado `CONVERTIDA`);
/// - `REJEITADA`, `CANCELADA` e `EXPIRADA` liberam o que não foi convertido (R9: reserva 20 e
///   fill de 0,5 de 2 → converte 5 e libera 15). O estado fica `CONVERTIDA` se algo foi
///   convertido e `LIBERADA` se nada foi.
/// - O convertido continua **comprometido** enquanto a posição estiver aberta (SPEC-002 P7):
///   volta ao orçamento (`devolvido`) com os fills das saídas e stops do robô no mesmo símbolo,
///   venue, ambiente, conta e mercado, na proporção da quantidade encerrada, das entradas mais
///   antigas para as mais novas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NovaReserva {
    pub ativo: String,
    pub valor: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reserva {
    pub ativo: String,
    pub valor: Decimal,
    pub liberado: Decimal,
    pub convertido: Decimal,
    /// Parte do convertido que voltou ao orçamento com fills de saída (P7).
    pub devolvido: Decimal,
    pub estado: String,
}

impl Reserva {
    /// O que ainda espera execução: `valor − liberado − convertido`.
    pub fn restante(&self) -> Decimal {
        self.valor - self.liberado - self.convertido
    }

    /// O que ocupa o orçamento (P7): o restante mais o convertido de posição ainda aberta,
    /// `valor − liberado − devolvido`.
    pub fn comprometido(&self) -> Decimal {
        self.valor - self.liberado - self.devolvido
    }
}

/// O que está comprometido numa venue, ambiente e conta, lido dentro da transação da entrada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExposicaoReservada {
    /// Soma do comprometido ([`Reserva::comprometido`]) das reservas no ativo pedido: o que
    /// espera execução mais o convertido em posições ainda abertas (SPEC-002 P7).
    pub reservado: Decimal,
    /// Reservas `ATIVAS` em qualquer ativo: as entradas que ainda não tiveram desfecho.
    pub reservas_ativas: u32,
}

/// Stop e alvo da posição que uma entrada abre (R7.D1). Gravados com a intenção, na mesma
/// transação: uma posição do robô nunca existe sem eles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Protecao {
    pub stop: Decimal,
    pub alvo: Option<Decimal>,
}

/// Uma posição do robô Python (`estado/<modo>_spot.json`) a importar (R7.D4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosicaoImportada {
    pub simbolo: Simbolo,
    pub qtd: Decimal,
    pub entrada: Decimal,
    pub protecao: Protecao,
    pub aberta_em: DateTime<Utc>,
}

/// Saldo do paper Python, que vira lançamentos no razão (só no paper: na corretora, o saldo é o
/// da conta).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaixaImportado {
    /// Moeda de cotação.
    pub ativo: String,
    /// `caixa` do Python − `capital_inicial` da configuração: o razão do paper começa no
    /// capital inicial.
    pub ajuste: Decimal,
}

/// O que importar de um arquivo do Python, de uma vez (spot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Importacao {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    /// Nome do arquivo (ex.: `demo_spot.json`). Uma importação por arquivo e conta.
    pub arquivo: String,
    /// SHA-256 do conteúdo, em hexadecimal minúsculo.
    pub sha256: String,
    pub posicoes: Vec<PosicaoImportada>,
    pub caixa: Option<CaixaImportado>,
    /// Base da perda diária gravada pelo Python, para o dia dado.
    pub base_do_dia: Option<(NaiveDate, Decimal)>,
    pub em: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultadoImportacao {
    Importada {
        posicoes: usize,
    },
    /// O mesmo arquivo (mesmo SHA-256) já foi importado: nada muda.
    JaImportada {
        em: DateTime<Utc>,
    },
    /// Um arquivo com o mesmo nome e outro conteúdo já foi importado: nada muda; o operador
    /// precisa conferir (o robô Python rodou de novo?).
    ArquivoMudou {
        em: DateTime<Utc>,
    },
}

/// Valores de um fill que podem divergir entre duas leituras do mesmo negócio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValoresFill {
    pub client_order_id: String,
    pub lado: LadoOrdem,
    pub qtd: Decimal,
    pub preco: Decimal,
    pub comissao: Decimal,
    pub ativo_comissao: String,
    pub pnl_realizado: Decimal,
}

/// Negócio recebido de novo com valores diferentes dos gravados (R7b.D1). O gravado vale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DivergenciaFill {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub id_negocio: String,
    pub gravado: ValoresFill,
    pub recebido: ValoresFill,
    pub registrada_em: DateTime<Utc>,
}

/// Venda manual (fill de venda sem intenção do robô) num símbolo com posição do robô, feita
/// depois que a posição abriu, com o que ainda não foi liberado (R7b.D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendaManualLivre {
    pub id_negocio: String,
    pub em: DateTime<Utc>,
    pub qtd: Decimal,
    /// `qtd` menos o já usado como prova de liberações.
    pub livre: Decimal,
}

/// Pedido do operador para liberar parte de uma posição do robô vendida fora dele (R7b.D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoLiberacao {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub qtd: Decimal,
    pub autor: String,
    pub motivo: String,
}

/// Liberação gravada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Liberacao {
    pub simbolo: Simbolo,
    pub qtd: Decimal,
    /// O que voltou ao orçamento, na proporção da quantidade (SPEC-002 P7).
    pub orcamento_devolvido: Decimal,
    pub autor: String,
    pub motivo: String,
    pub criada_em: DateTime<Utc>,
    /// Fills de venda manual que provam a liberação: (id do negócio, quantidade usada).
    pub provas: Vec<(String, Decimal)>,
}

/// Posição aberta pelo robô num símbolo, lida dos fills gravados (spot: só comprada; futuros:
/// comprada ou vendida, R8.D2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosicaoAberta {
    pub simbolo: Simbolo,
    pub lado: Lado,
    /// Tamanho da posição, sempre positivo: |compras − vendas|, menos a comissão paga no ativo
    /// base no spot, nos fills das ordens do robô no símbolo (fill de ordem manual não conta,
    /// R7.D4).
    pub qtd: Decimal,
    /// Entrada mais recente com fill no símbolo.
    pub decision_id_entrada: DecisionId,
    /// Preço médio dos fills dessa entrada.
    pub entrada: Decimal,
    /// Primeiro fill dessa entrada.
    pub aberta_em: DateTime<Utc>,
    /// `None` só para entradas gravadas sem proteção (antes da R7.D1).
    pub protecao: Option<Protecao>,
}

/// Resultado de [`Banco::registrar_funding`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultadoFunding {
    /// Gravado agora, com o lançamento no razão.
    Novo,
    /// Já gravado com os mesmos valores: nada muda.
    Repetido,
    /// Já gravado com outros valores: nada muda e o gravado vale (quem chamou alerta).
    Divergente { gravado: Funding },
}

/// Base da perda diária gravada (SPEC-002 P8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDia {
    pub dia: NaiveDate,
    pub capital_inicio: Decimal,
}

/// Intenção lida do banco.
#[derive(Debug, Clone, PartialEq)]
pub struct IntencaoGravada {
    pub venue: String,
    pub intencao: Intencao,
    pub atualizada_em: DateTime<Utc>,
}

/// Resultado de uma tentativa de envio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultadoEnvio {
    Aceita,
    Rejeitada,
    /// Timeout, -1007, 5xx: a intenção vai para `INCERTA`.
    Desconhecido,
    /// Nada foi enviado (429/418).
    LimiteTaxa,
}

impl ResultadoEnvio {
    fn texto(self) -> &'static str {
        match self {
            ResultadoEnvio::Aceita => "ACEITA",
            ResultadoEnvio::Rejeitada => "REJEITADA",
            ResultadoEnvio::Desconhecido => "DESCONHECIDO",
            ResultadoEnvio::LimiteTaxa => "LIMITE_TAXA",
        }
    }

    fn ler(s: &str) -> Res<Self> {
        match s {
            "ACEITA" => Ok(ResultadoEnvio::Aceita),
            "REJEITADA" => Ok(ResultadoEnvio::Rejeitada),
            "DESCONHECIDO" => Ok(ResultadoEnvio::Desconhecido),
            "LIMITE_TAXA" => Ok(ResultadoEnvio::LimiteTaxa),
            _ => Err(ErroArmazenamento::Corrompido(format!("resultado: {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TentativaEnvio {
    pub iniciada_em: DateTime<Utc>,
    pub resultado: Option<ResultadoEnvio>,
    pub detalhe: Option<String>,
    pub concluida_em: Option<DateTime<Utc>>,
}

/// O que a corretora disse da ordem de uma intenção.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdemGravada {
    pub id_ordem_corretora: Option<String>,
    pub qtd_executada: Decimal,
    pub atualizada_em: DateTime<Utc>,
}

/// Resultado de uma consulta do reconciliador pelo client id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultadoConsulta {
    /// A corretora mostrou a ordem.
    Achada,
    /// A corretora respondeu que não a conhece (não prova ausência sozinha).
    NaoEncontrada,
    /// Não foi possível consultar.
    Falhou,
}

impl ResultadoConsulta {
    fn texto(self) -> &'static str {
        match self {
            ResultadoConsulta::Achada => "ACHADA",
            ResultadoConsulta::NaoEncontrada => "NAO_ENCONTRADA",
            ResultadoConsulta::Falhou => "FALHOU",
        }
    }

    fn ler(s: &str) -> Res<Self> {
        match s {
            "ACHADA" => Ok(ResultadoConsulta::Achada),
            "NAO_ENCONTRADA" => Ok(ResultadoConsulta::NaoEncontrada),
            "FALHOU" => Ok(ResultadoConsulta::Falhou),
            _ => Err(ErroArmazenamento::Corrompido(format!("consulta: {s:?}"))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consulta {
    pub resultado: ResultadoConsulta,
    pub em: DateTime<Utc>,
}

/// Comando auditado do operador (R13). Autor e motivo são obrigatórios e ficam gravados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComandoOperador {
    pub autor: String,
    pub motivo: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lancamento {
    pub origem: String,
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub ativo: String,
    pub motivo: String,
    pub valor: Decimal,
}

/// Uma conexão com o banco. Cada processo ou thread abre a sua.
#[derive(Debug)]
pub struct Banco {
    conn: Connection,
}

impl Banco {
    /// Abre (ou cria) o arquivo, liga WAL e aplica as migrações que faltam.
    pub fn abrir(caminho: &Path) -> Res<Self> {
        let conn = Connection::open(caminho)?;
        let modo: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !modo.eq_ignore_ascii_case("wal") {
            return Err(ErroArmazenamento::Invalida(
                "o banco não aceitou o modo WAL",
            ));
        }
        Self::preparar(conn)
    }

    /// Banco só em memória (testes). Sem WAL, que não existe em memória.
    pub fn em_memoria() -> Res<Self> {
        Self::preparar(Connection::open_in_memory()?)
    }

    fn preparar(mut conn: Connection) -> Res<Self> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "synchronous", "FULL")?;
        migracoes::migrar(&mut conn)?;
        Ok(Banco { conn })
    }

    pub fn versao_esquema(&self) -> Res<i64> {
        migracoes::versao_atual(&self.conn)
    }

    /// Modo do diário (`wal` para arquivo).
    pub fn modo_diario(&self) -> Res<String> {
        Ok(self
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))?)
    }

    // --- intenções -------------------------------------------------------------------------

    /// Grava a intenção (em `PREPARADA`) e, se houver, a reserva, na mesma transação.
    pub fn inserir_intencao(
        &mut self,
        venue: &str,
        i: &Intencao,
        reserva: Option<&NovaReserva>,
    ) -> Res<()> {
        self.inserir(venue, i, reserva, None, false, SEM_DECISAO)
            .map(sem_recusa)
    }

    /// Como [`Banco::inserir_intencao`], para uma **entrada**: na mesma transação, recusa com
    /// `SimboloBloqueado` se outra intenção do símbolo (mesma venue, ambiente, conta e mercado)
    /// estiver em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO` (R16). A própria decisão não conta:
    /// gravá-la de novo continua dando `Duplicada`.
    pub fn inserir_entrada(
        &mut self,
        venue: &str,
        i: &Intencao,
        reserva: Option<&NovaReserva>,
    ) -> Res<()> {
        self.inserir(venue, i, reserva, None, true, SEM_DECISAO)
            .map(sem_recusa)
    }

    /// Como [`Banco::inserir_entrada`], com reserva obrigatória e uma decisão de risco tomada
    /// **dentro da mesma transação `IMMEDIATE`** (R5.D2). `decidir` recebe o que já está
    /// reservado (lido com a trava de escrita tomada) e aprova ou recusa. Duas conexões que
    /// pedem ao mesmo tempo são servidas uma depois da outra, e a segunda já vê a reserva da
    /// primeira.
    ///
    /// - `Ok(Ok(()))`: intenção e reserva gravadas.
    /// - `Ok(Err(recusa))`: `decidir` recusou; nada foi gravado.
    /// - `Err(_)`: erro do banco, `SimboloBloqueado` (conferido antes de `decidir`) ou
    ///   `Duplicada` (a decisão já existe; `decidir` não é chamada, para a retomada não ser
    ///   recusada pela própria reserva).
    pub fn inserir_entrada_avaliada<E>(
        &mut self,
        venue: &str,
        i: &Intencao,
        reserva: &NovaReserva,
        decidir: impl FnOnce(&ExposicaoReservada) -> Result<(), E>,
    ) -> Res<Result<(), E>> {
        self.inserir(venue, i, Some(reserva), None, true, Some(decidir))
    }

    /// Como [`Banco::inserir_entrada_avaliada`], gravando também o stop e o alvo da posição
    /// (R7.D1), na mesma transação. É o caminho das entradas do laço ao vivo.
    pub fn inserir_entrada_protegida<E>(
        &mut self,
        venue: &str,
        i: &Intencao,
        reserva: &NovaReserva,
        protecao: &Protecao,
        decidir: impl FnOnce(&ExposicaoReservada) -> Result<(), E>,
    ) -> Res<Result<(), E>> {
        if protecao.stop <= Decimal::ZERO || protecao.alvo.is_some_and(|a| a <= Decimal::ZERO) {
            return Err(ErroArmazenamento::Invalida("stop ou alvo ≤ 0"));
        }
        self.inserir(venue, i, Some(reserva), Some(protecao), true, Some(decidir))
    }

    /// O que está reservado agora (fora de transação; para relatório e testes).
    pub fn exposicao_reservada(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        ativo: &str,
    ) -> Res<ExposicaoReservada> {
        exposicao_reservada(&self.conn, venue, ambiente, conta, ativo)
    }

    fn inserir<E>(
        &mut self,
        venue: &str,
        i: &Intencao,
        reserva: Option<&NovaReserva>,
        protecao: Option<&Protecao>,
        exigir_simbolo_livre: bool,
        decidir: Option<impl FnOnce(&ExposicaoReservada) -> Result<(), E>>,
    ) -> Res<Result<(), E>> {
        if venue.trim().is_empty() {
            return Err(ErroArmazenamento::Invalida("venue vazio"));
        }
        if i.estado() != EstadoOrdem::Preparada {
            return Err(ErroArmazenamento::Invalida(
                "intenção nova deve estar em PREPARADA",
            ));
        }
        if let Some(r) = reserva
            && (r.valor <= Decimal::ZERO || r.ativo.trim().is_empty())
        {
            return Err(ErroArmazenamento::Invalida(
                "reserva sem ativo ou com valor ≤ 0",
            ));
        }
        let criada = texto::instante(i.criada_em());
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if exigir_simbolo_livre
            && simbolo_pendente(
                &tx,
                venue,
                i.ambiente(),
                i.conta(),
                i.mercado(),
                i.simbolo(),
                Some(i.decision_id()),
            )?
        {
            return Err(ErroArmazenamento::SimboloBloqueado(i.simbolo().to_string()));
        }
        if let Some(decidir) = decidir {
            let r = reserva.ok_or(ErroArmazenamento::Invalida(
                "entrada avaliada exige reserva",
            ))?;
            let existe: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM intencoes WHERE decision_id = ?1)",
                [i.decision_id().como_str()],
                |r| r.get(0),
            )?;
            if existe {
                return Err(ErroArmazenamento::Duplicada(format!(
                    "intenção {}",
                    i.decision_id().como_str()
                )));
            }
            let exposicao = exposicao_reservada(&tx, venue, i.ambiente(), i.conta(), &r.ativo)?;
            if let Err(recusa) = decidir(&exposicao) {
                return Ok(Err(recusa));
            }
        }
        let id = gravar_intencao(&tx, venue, i, exigir_simbolo_livre)?;
        if let Some(p) = protecao {
            tx.execute(
                "INSERT INTO protecoes (intencao_id, stop, alvo) VALUES (?1, ?2, ?3)",
                params![id, p.stop.to_string(), p.alvo.map(|a| a.to_string())],
            )?;
        }
        if let Some(r) = reserva {
            tx.execute(
                "INSERT INTO reservas (intencao_id, venue, ambiente, conta, ativo, valor, estado,
                     criada_em, atualizada_em)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'ATIVA', ?7, ?7)",
                params![
                    id,
                    venue,
                    texto::ambiente(i.ambiente()),
                    i.conta(),
                    r.ativo,
                    r.valor.to_string(),
                    criada,
                ],
            )?;
        }
        tx.commit()?;
        Ok(Ok(()))
    }

    pub fn intencao(&self, d: &DecisionId) -> Res<Option<IntencaoGravada>> {
        self.conn
            .query_row(
                &format!("{SELECT_INTENCAO} WHERE decision_id = ?1"),
                [d.como_str()],
                |r| Ok(ler_intencao(r)),
            )
            .optional()?
            .transpose()
    }

    /// Intenção pela chave externa (venue, ambiente, conta, mercado, client id).
    pub fn intencao_por_client_id(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
        id: &ClientOrderId,
    ) -> Res<Option<IntencaoGravada>> {
        self.conn
            .query_row(
                &format!(
                    "{SELECT_INTENCAO} WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3
                     AND mercado = ?4 AND tipo_id_externo = ?5 AND id_externo = ?6"
                ),
                params![
                    venue,
                    texto::ambiente(ambiente),
                    conta,
                    texto::mercado(mercado),
                    TIPO_CLIENT_ORDER_ID,
                    id.como_str()
                ],
                |r| Ok(ler_intencao(r)),
            )
            .optional()?
            .transpose()
    }

    /// Intenções em qualquer dos estados, na ordem de gravação (o reconciliador usa
    /// `EM_ENVIO`, `INCERTA` e `EM_CONCILIACAO`).
    pub fn intencoes_nos_estados(&self, estados: &[EstadoOrdem]) -> Res<Vec<IntencaoGravada>> {
        let mut st = self
            .conn
            .prepare(&format!("{SELECT_INTENCAO} WHERE estado = ?1 ORDER BY id"))?;
        let mut todas = Vec::new();
        for e in estados {
            let linhas = st.query_map([e.nome()], |r| {
                Ok((r.get::<_, i64>("id")?, ler_intencao(r)))
            })?;
            for l in linhas {
                let (id, i) = l?;
                todas.push((id, i?));
            }
        }
        todas.sort_by_key(|(id, _)| *id);
        todas.dedup_by_key(|(id, _)| *id);
        Ok(todas.into_iter().map(|(_, i)| i).collect())
    }

    /// Muda o estado validando pelo domínio, numa transação `IMMEDIATE`. `EM_ENVIO` só por
    /// [`Banco::iniciar_envio`], que também grava a tentativa.
    pub fn transicionar(
        &mut self,
        d: &DecisionId,
        para: EstadoOrdem,
        em: DateTime<Utc>,
    ) -> Res<Transicao> {
        if para == EstadoOrdem::EmEnvio {
            return Err(ErroArmazenamento::Invalida("EM_ENVIO só por iniciar_envio"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let t = mudar_estado(&tx, d, para, em, Origem::Sistema)?.1;
        tx.commit()?;
        Ok(t)
    }

    /// `PREPARADA → EM_ENVIO` e registro da tentativa, na mesma transação, ANTES da rede (R3).
    /// Uma segunda chamada para a mesma intenção falha (domínio e `UNIQUE` do banco).
    pub fn iniciar_envio(&mut self, d: &DecisionId, em: DateTime<Utc>) -> Res<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, _) = mudar_estado(&tx, d, EstadoOrdem::EmEnvio, em, Origem::Sistema)?;
        tx.execute(
            "INSERT INTO tentativas_envio (intencao_id, iniciada_em) VALUES (?1, ?2)",
            params![id, texto::instante(em)],
        )
        .map_err(|e| duplicada(e, || format!("tentativa de envio de {}", d.como_str())))?;
        tx.commit()?;
        Ok(())
    }

    /// Anota o resultado da tentativa (uma vez). Não muda o estado da intenção.
    pub fn concluir_envio(
        &mut self,
        d: &DecisionId,
        resultado: ResultadoEnvio,
        detalhe: &str,
        em: DateTime<Utc>,
    ) -> Res<()> {
        let n = self.conn.execute(
            "UPDATE tentativas_envio SET resultado = ?1, detalhe = ?2, concluida_em = ?3
             WHERE resultado IS NULL
               AND intencao_id = (SELECT id FROM intencoes WHERE decision_id = ?4)",
            params![
                resultado.texto(),
                detalhe,
                texto::instante(em),
                d.como_str()
            ],
        )?;
        if n == 1 {
            Ok(())
        } else {
            Err(ErroArmazenamento::NaoEncontrada(format!(
                "tentativa aberta de {}",
                d.como_str()
            )))
        }
    }

    pub fn tentativas_envio(&self, d: &DecisionId) -> Res<Vec<TentativaEnvio>> {
        let mut st = self.conn.prepare(
            "SELECT t.iniciada_em, t.resultado, t.detalhe, t.concluida_em
             FROM tentativas_envio t JOIN intencoes i ON i.id = t.intencao_id
             WHERE i.decision_id = ?1 ORDER BY t.id",
        )?;
        let linhas = st.query_map([d.como_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut v = Vec::new();
        for l in linhas {
            let (ini, res, det, fim) = l?;
            v.push(TentativaEnvio {
                iniciada_em: texto::ler_instante(&ini)?,
                resultado: res.as_deref().map(ResultadoEnvio::ler).transpose()?,
                detalhe: det,
                concluida_em: fim.as_deref().map(texto::ler_instante).transpose()?,
            });
        }
        Ok(v)
    }

    /// Grava a tentativa de cancelamento da intenção, antes de chamar a corretora (R8.D3). Uma
    /// por intenção: a segunda é `Duplicada`, e quem chama não cancela de novo. Só para ordem
    /// viva (`ABERTA` ou `PARCIAL`); o estado não muda aqui.
    pub fn iniciar_cancelamento(&mut self, d: &DecisionId, em: DateTime<Utc>) -> Res<()> {
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let achada: Option<(i64, String)> = tx
            .query_row(
                "SELECT id, estado FROM intencoes WHERE decision_id = ?1",
                [d.como_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, estado)) = achada else {
            return Err(ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()));
        };
        // A tentativa que já houve vale antes do estado: depois de cancelada, a resposta
        // continua sendo "já tentado".
        let ja: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM tentativas_cancelamento WHERE intencao_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if ja {
            return Err(ErroArmazenamento::Duplicada(format!(
                "cancelamento de {}",
                d.como_str()
            )));
        }
        if !matches!(
            texto::ler_estado(&estado)?,
            EstadoOrdem::Aberta | EstadoOrdem::Parcial
        ) {
            return Err(ErroArmazenamento::Invalida(
                "só se cancela ordem ABERTA ou PARCIAL",
            ));
        }
        tx.execute(
            "INSERT INTO tentativas_cancelamento (intencao_id, iniciada_em) VALUES (?1, ?2)",
            params![id, texto::instante(em)],
        )
        .map_err(|e| duplicada(e, || format!("cancelamento de {}", d.como_str())))?;
        tx.commit()?;
        Ok(())
    }

    /// Anota o resultado da tentativa de cancelamento (uma vez). Não muda o estado da intenção.
    pub fn concluir_cancelamento(
        &mut self,
        d: &DecisionId,
        resultado: ResultadoEnvio,
        detalhe: &str,
        em: DateTime<Utc>,
    ) -> Res<()> {
        let n = self.conn.execute(
            "UPDATE tentativas_cancelamento SET resultado = ?1, detalhe = ?2, concluida_em = ?3
             WHERE resultado IS NULL
               AND intencao_id = (SELECT id FROM intencoes WHERE decision_id = ?4)",
            params![
                resultado.texto(),
                detalhe,
                texto::instante(em),
                d.como_str()
            ],
        )?;
        if n == 1 {
            Ok(())
        } else {
            Err(ErroArmazenamento::NaoEncontrada(format!(
                "cancelamento aberto de {}",
                d.como_str()
            )))
        }
    }

    /// A tentativa de cancelamento da intenção, se houve (o tipo é o mesmo da de envio).
    pub fn tentativa_cancelamento(&self, d: &DecisionId) -> Res<Option<TentativaEnvio>> {
        let r = self
            .conn
            .query_row(
                "SELECT t.iniciada_em, t.resultado, t.detalhe, t.concluida_em
                 FROM tentativas_cancelamento t JOIN intencoes i ON i.id = t.intencao_id
                 WHERE i.decision_id = ?1",
                [d.como_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?;
        r.map(|(ini, res, det, fim)| {
            Ok(TentativaEnvio {
                iniciada_em: texto::ler_instante(&ini)?,
                resultado: res.as_deref().map(ResultadoEnvio::ler).transpose()?,
                detalhe: det,
                concluida_em: fim.as_deref().map(texto::ler_instante).transpose()?,
            })
        })
        .transpose()
    }

    /// Total de tentativas de envio gravadas (todas as intenções).
    pub fn total_tentativas_envio(&self) -> Res<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM tentativas_envio", [], |r| r.get(0))?)
    }

    pub fn reserva(&self, d: &DecisionId) -> Res<Option<Reserva>> {
        let r = self
            .conn
            .query_row(
                "SELECT r.ativo, r.valor, r.liberado, r.convertido, r.devolvido, r.estado
                 FROM reservas r JOIN intencoes i ON i.id = r.intencao_id
                 WHERE i.decision_id = ?1",
                [d.como_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()?;
        r.map(|(ativo, valor, liberado, convertido, devolvido, estado)| {
            Ok(Reserva {
                ativo,
                valor: texto::ler_decimal(&valor)?,
                liberado: texto::ler_decimal(&liberado)?,
                convertido: texto::ler_decimal(&convertido)?,
                devolvido: texto::ler_decimal(&devolvido)?,
                estado,
            })
        })
        .transpose()
    }

    // --- descarte de PREPARADA velha (SPEC-003 R17) -----------------------------------------

    /// Leva uma intenção ainda em `PREPARADA` (nada foi à rede) a `CANCELADA`, libera a reserva
    /// inteira e grava o motivo, numa transação. Devolve `false`, sem mudar nada, se ela já
    /// saiu de `PREPARADA` (um emissor começou o envio): depois de `EM_ENVIO`, nunca descarta.
    pub fn descartar_preparada(
        &mut self,
        d: &DecisionId,
        motivo: &str,
        em: DateTime<Utc>,
    ) -> Res<bool> {
        if motivo.trim().is_empty() {
            return Err(ErroArmazenamento::Invalida("descarte sem motivo"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let estado: String = tx
            .query_row(
                "SELECT estado FROM intencoes WHERE decision_id = ?1",
                [d.como_str()],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()))?;
        if texto::ler_estado(&estado)? != EstadoOrdem::Preparada {
            return Ok(false);
        }
        let (id, _) = mudar_estado(&tx, d, EstadoOrdem::Cancelada, em, Origem::Descarte)?;
        tx.execute(
            "INSERT INTO descartes (intencao_id, motivo, em) VALUES (?1, ?2, ?3)",
            params![id, motivo, texto::instante(em)],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Motivo e instante do descarte da intenção, se houve.
    pub fn descarte(&self, d: &DecisionId) -> Res<Option<(String, DateTime<Utc>)>> {
        let r: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT x.motivo, x.em FROM descartes x JOIN intencoes i ON i.id = x.intencao_id
                 WHERE i.decision_id = ?1",
                [d.como_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        r.map(|(m, em)| Ok((m, texto::ler_instante(&em)?)))
            .transpose()
    }

    // --- posições do robô (R7.D1) ---------------------------------------------------------

    /// Stop e alvo gravados com a intenção, se houver.
    pub fn protecao(&self, d: &DecisionId) -> Res<Option<Protecao>> {
        let r: Option<(String, Option<String>)> = self
            .conn
            .query_row(
                "SELECT p.stop, p.alvo FROM protecoes p JOIN intencoes i ON i.id = p.intencao_id
                 WHERE i.decision_id = ?1",
                [d.como_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        r.map(|(s, a)| {
            Ok(Protecao {
                stop: texto::ler_decimal(&s)?,
                alvo: a.as_deref().map(texto::ler_decimal).transpose()?,
            })
        })
        .transpose()
    }

    /// Posições do robô na venue, ambiente, conta e mercado, a partir dos fills gravados.
    ///
    /// Por símbolo: `qtd` = compras − vendas − comissão paga no ativo base, só nos fills de
    /// ordens do robô (client id de uma intenção gravada). Negócio manual não entra: o robô só
    /// administra o que ele abriu, como o Python, e a primeira leitura dos negócios de um
    /// símbolo traz o histórico manual da conta (R7.D4). Só entra quem tem
    /// `qtd > 0` e ao menos uma entrada com fill; a entrada que vale (preço médio, abertura,
    /// stop e alvo) é a mais recente com fill. Spot: a posição é sempre comprada; futuros
    /// chegam na R8.
    pub fn posicoes_abertas(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
    ) -> Res<Vec<PosicaoAberta>> {
        posicoes_abertas_em(&self.conn, venue, ambiente, conta, mercado)
    }

    // --- futuros (R8.D2) ------------------------------------------------------------------

    /// Grava o stop na corretora (STOP_MARKET `reduceOnly`) de uma entrada de futuros e o
    /// vínculo entre os dois, numa transação só. O stop é uma intenção comum (`PREPARADA`, sem
    /// reserva, `entrada = 0`): o envio, a reconciliação e os fills seguem o caminho de sempre, e
    /// o fill dele fecha a posição e devolve o orçamento como uma saída.
    ///
    /// Recusa com `StopRecusado`, sem gravar nada, se:
    /// - a entrada não existe, não é entrada, não é de futuros ou não tem proteção gravada;
    /// - o stop não é STOP_MARKET `reduceOnly` no disparo da proteção, no lado que fecha a
    ///   posição, na mesma venue, ambiente, conta, mercado e símbolo;
    /// - a entrada ainda não teve fill, ou o stop é maior que o executado da entrada;
    /// - a entrada já tem stop (um por entrada: retomar não cria outro).
    pub fn inserir_stop_da_entrada(
        &mut self,
        venue: &str,
        entrada: &DecisionId,
        stop: &Intencao,
    ) -> Res<()> {
        let recusa = |m: String| Err(ErroArmazenamento::StopRecusado(m));
        if stop.estado() != EstadoOrdem::Preparada {
            return Err(ErroArmazenamento::Invalida(
                "intenção nova deve estar em PREPARADA",
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(e) = ler_intencao_tx(&tx, entrada)? else {
            return recusa(format!("entrada {} desconhecida", entrada.como_str()));
        };
        let (entrada_id, e_entrada, ei) = e;
        if !e_entrada {
            return recusa(format!("{} não é entrada", entrada.como_str()));
        }
        if ei.intencao.mercado() != Mercado::Futuros {
            return recusa("stop na corretora só em futuros".to_owned());
        }
        if ei.venue != venue
            || ei.intencao.ambiente() != stop.ambiente()
            || ei.intencao.conta() != stop.conta()
            || ei.intencao.mercado() != stop.mercado()
            || ei.intencao.simbolo() != stop.simbolo()
        {
            return recusa("stop de outra venue, ambiente, conta, mercado ou símbolo".to_owned());
        }
        let protecao: Option<String> = tx
            .query_row(
                "SELECT stop FROM protecoes WHERE intencao_id = ?1",
                [entrada_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(disparo_gravado) = protecao else {
            return recusa("entrada sem proteção gravada".to_owned());
        };
        let disparo_gravado = texto::ler_decimal(&disparo_gravado)?;
        match stop.tipo() {
            TipoOrdem::StopMercado { disparo } if disparo == disparo_gravado => {}
            TipoOrdem::StopMercado { disparo } => {
                return recusa(format!(
                    "disparo {disparo} diferente do stop gravado {disparo_gravado}"
                ));
            }
            TipoOrdem::Mercado => return recusa("stop deve ser STOP_MARKET".to_owned()),
        }
        let fecha = match ei.intencao.lado() {
            LadoOrdem::Compra => LadoOrdem::Venda,
            LadoOrdem::Venda => LadoOrdem::Compra,
        };
        if stop.lado() != fecha || !stop.reduzir_apenas() {
            return recusa("stop deve fechar a posição, com reduceOnly".to_owned());
        }
        let mut st = tx.prepare(
            "SELECT qtd FROM fills WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3
             AND mercado = ?4 AND simbolo = ?5 AND id_externo = ?6",
        )?;
        let mut executado = Decimal::ZERO;
        for q in st.query_map(
            params![
                venue,
                texto::ambiente(ei.intencao.ambiente()),
                ei.intencao.conta(),
                texto::mercado(ei.intencao.mercado()),
                ei.intencao.simbolo().to_string(),
                ei.intencao.client_order_id().como_str()
            ],
            |r| r.get::<_, String>(0),
        )? {
            executado = executado
                .checked_add(texto::ler_decimal(&q?)?)
                .ok_or_else(estouro)?;
        }
        drop(st);
        if executado <= Decimal::ZERO {
            return recusa("entrada sem fill".to_owned());
        }
        if stop.qtd() > executado {
            return recusa(format!(
                "stop de {} maior que o executado da entrada {executado}",
                stop.qtd()
            ));
        }
        let ja: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM stops_corretora WHERE entrada_id = ?1)",
            [entrada_id],
            |r| r.get(0),
        )?;
        if ja {
            return recusa(format!("a entrada {} já tem stop", entrada.como_str()));
        }
        let stop_id = gravar_intencao(&tx, venue, stop, false)?;
        tx.execute(
            "INSERT INTO stops_corretora (entrada_id, stop_id, criado_em) VALUES (?1, ?2, ?3)",
            params![entrada_id, stop_id, texto::instante(stop.criada_em())],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// O stop na corretora gravado para a entrada, se houver.
    pub fn stop_da_entrada(&self, entrada: &DecisionId) -> Res<Option<IntencaoGravada>> {
        let mut st = self.conn.prepare(
            "SELECT s.* FROM intencoes s
             JOIN stops_corretora v ON v.stop_id = s.id
             JOIN intencoes e ON e.id = v.entrada_id
             WHERE e.decision_id = ?1",
        )?;
        let mut linhas = st.query([entrada.como_str()])?;
        match linhas.next()? {
            Some(r) => Ok(Some(ler_intencao(r)?)),
            None => Ok(None),
        }
    }

    /// Grava um pagamento de funding e o lançamento dele no razão (motivo `funding`, no ativo
    /// do pagamento), numa transação só. O mesmo pagamento de novo não muda nada; com outros
    /// valores, também não, e volta como [`ResultadoFunding::Divergente`].
    pub fn registrar_funding(&mut self, f: &Funding) -> Res<ResultadoFunding> {
        if [&f.venue, &f.conta, &f.id_externo, &f.ativo]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(ErroArmazenamento::Invalida(
                "funding com identificador vazio",
            ));
        }
        let agora = texto::instante(Utc::now());
        let amb = texto::ambiente(f.ambiente);
        let simbolo = f.simbolo.to_string();
        let em = texto::instante(f.em);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "INSERT INTO funding (venue, ambiente, conta, simbolo, id_externo, valor, ativo, em,
                 registrado_em) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (venue, ambiente, conta, simbolo, em) DO NOTHING",
            params![
                f.venue,
                amb,
                f.conta,
                simbolo,
                f.id_externo,
                f.valor.to_string(),
                f.ativo,
                em,
                agora
            ],
        )?;
        if n == 0 {
            let (id_externo, valor, ativo): (String, String, String) = tx.query_row(
                "SELECT id_externo, valor, ativo FROM funding
                 WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND simbolo = ?4 AND em = ?5",
                params![f.venue, amb, f.conta, simbolo, em],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            let gravado = Funding {
                id_externo,
                valor: texto::ler_decimal(&valor)?,
                ativo,
                ..f.clone()
            };
            return Ok(if &gravado == f {
                ResultadoFunding::Repetido
            } else {
                ResultadoFunding::Divergente { gravado }
            });
        }
        if !f.valor.is_zero() {
            tx.execute(
                "INSERT INTO lancamentos (origem, fill_id, venue, ambiente, conta, ativo, motivo,
                     valor, registrado_em) VALUES (?1, NULL, ?2, ?3, ?4, ?5, 'funding', ?6, ?7)",
                params![
                    format!("funding/{}/{amb}/{}/{simbolo}/{em}", f.venue, f.conta),
                    f.venue,
                    amb,
                    f.conta,
                    f.ativo,
                    f.valor.to_string(),
                    agora
                ],
            )?;
        }
        tx.commit()?;
        Ok(ResultadoFunding::Novo)
    }

    /// Pagamentos de funding da venue, ambiente e conta, na ordem do instante.
    pub fn fundings(&self, venue: &str, ambiente: Ambiente, conta: &str) -> Res<Vec<Funding>> {
        let mut st = self.conn.prepare(
            "SELECT simbolo, id_externo, valor, ativo, em FROM funding
             WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 ORDER BY em, id",
        )?;
        let linhas = st
            .query_map(params![venue, texto::ambiente(ambiente), conta], |r| {
                (0..5)
                    .map(|i| r.get::<_, String>(i))
                    .collect::<Result<Vec<_>, _>>()
            })?
            .collect::<Result<Vec<_>, _>>()?;
        linhas
            .iter()
            .map(|c| {
                Ok(Funding {
                    venue: venue.to_owned(),
                    ambiente,
                    conta: conta.to_owned(),
                    simbolo: texto::ler_simbolo(&c[0])?,
                    id_externo: c[1].clone(),
                    valor: texto::ler_decimal(&c[2])?,
                    ativo: c[3].clone(),
                    em: texto::ler_instante(&c[4])?,
                })
            })
            .collect()
    }

    // --- base da perda diária (SPEC-002 P8) -------------------------------------------------

    /// A base da perda diária de hoje (dia UTC de `agora`) para a venue, ambiente e conta.
    ///
    /// Na primeira chamada do dia grava `capital` como base; as seguintes, em qualquer conexão
    /// ou depois de reiniciar, devolvem a gravada. Com o relógio voltando para antes do último
    /// dia gravado, devolve esse último (como `autotrade_risco::DiaRisco::atualizar`): trocar a
    /// base afrouxaria o limite. Tudo numa transação `IMMEDIATE`: duas conexões no mesmo dia
    /// gravam uma base só.
    pub fn base_do_dia(
        &mut self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        agora: DateTime<Utc>,
        capital: Decimal,
    ) -> Res<BaseDia> {
        if venue.trim().is_empty() || conta.trim().is_empty() {
            return Err(ErroArmazenamento::Invalida("venue ou conta vazios"));
        }
        if capital < Decimal::ZERO {
            return Err(ErroArmazenamento::Invalida("capital negativo"));
        }
        let hoje = agora.date_naive();
        let amb = texto::ambiente(ambiente);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ultima: Option<(String, String)> = tx
            .query_row(
                "SELECT dia, capital_inicio FROM dias_risco
                 WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3
                 ORDER BY dia DESC LIMIT 1",
                params![venue, amb, conta],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((dia, cap)) = ultima {
            let dia = NaiveDate::parse_from_str(&dia, "%Y-%m-%d")
                .map_err(|_| ErroArmazenamento::Corrompido(format!("dia de risco {dia}")))?;
            if hoje <= dia {
                return Ok(BaseDia {
                    dia,
                    capital_inicio: texto::ler_decimal(&cap)?,
                });
            }
        }
        tx.execute(
            "INSERT INTO dias_risco (venue, ambiente, conta, dia, capital_inicio, gravado_em)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                venue,
                amb,
                conta,
                hoje.format("%Y-%m-%d").to_string(),
                capital.to_string(),
                texto::instante(agora)
            ],
        )?;
        tx.commit()?;
        Ok(BaseDia {
            dia: hoje,
            capital_inicio: capital,
        })
    }

    // --- ordens ----------------------------------------------------------------------------

    /// Grava o que a corretora disse da ordem. O id da corretora, uma vez conhecido, não muda;
    /// a quantidade executada só cresce (resposta antiga não desfaz execução, R7).
    pub fn gravar_ordem(
        &mut self,
        d: &DecisionId,
        id_ordem_corretora: Option<&str>,
        qtd_executada: Decimal,
        em: DateTime<Utc>,
    ) -> Res<OrdemGravada> {
        if qtd_executada < Decimal::ZERO {
            return Err(ErroArmazenamento::Invalida("quantidade executada negativa"));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (id, qtd): (i64, String) = tx
            .query_row(
                "SELECT id, qtd FROM intencoes WHERE decision_id = ?1",
                [d.como_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()))?;
        if qtd_executada > texto::ler_decimal(&qtd)? {
            return Err(ErroArmazenamento::Invalida(
                "quantidade executada maior que a da intenção",
            ));
        }
        let atual = ler_ordem(&tx, id)?;
        let agora = texto::instante(em);
        let gravada = match atual {
            None => {
                tx.execute(
                    "INSERT INTO ordens (intencao_id, id_ordem_corretora, qtd_executada,
                         criada_em, atualizada_em) VALUES (?1, ?2, ?3, ?4, ?4)",
                    params![id, id_ordem_corretora, qtd_executada.to_string(), agora],
                )?;
                OrdemGravada {
                    id_ordem_corretora: id_ordem_corretora.map(str::to_owned),
                    qtd_executada,
                    atualizada_em: em,
                }
            }
            Some(o) => {
                if let (Some(antigo), Some(novo)) = (&o.id_ordem_corretora, id_ordem_corretora)
                    && antigo != novo
                {
                    return Err(ErroArmazenamento::Corrompido(format!(
                        "ordem de {} com id {antigo:?} recebeu id {novo:?}",
                        d.como_str()
                    )));
                }
                let id_final = o
                    .id_ordem_corretora
                    .clone()
                    .or_else(|| id_ordem_corretora.map(str::to_owned));
                let qtd_final = o.qtd_executada.max(qtd_executada);
                tx.execute(
                    "UPDATE ordens SET id_ordem_corretora = ?1, qtd_executada = ?2,
                         atualizada_em = ?3 WHERE intencao_id = ?4",
                    params![id_final, qtd_final.to_string(), agora, id],
                )?;
                OrdemGravada {
                    id_ordem_corretora: id_final,
                    qtd_executada: qtd_final,
                    atualizada_em: em,
                }
            }
        };
        tx.commit()?;
        Ok(gravada)
    }

    pub fn ordem(&self, d: &DecisionId) -> Res<Option<OrdemGravada>> {
        let id: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM intencoes WHERE decision_id = ?1",
                [d.como_str()],
                |r| r.get(0),
            )
            .optional()?;
        match id {
            Some(id) => ler_ordem(&self.conn, id),
            None => Ok(None),
        }
    }

    // --- fills e lançamentos ---------------------------------------------------------------

    /// Registra o fill e os lançamentos dele, numa transação. Devolve `false` (e não lança
    /// nada) se o mesmo negócio já foi registrado: evento repetido = uma contabilização.
    ///
    /// Lançamentos: no spot, base ± qtd e cotação ∓ qtd × preço (motivo `negocio`); em
    /// qualquer mercado, a comissão sai do ativo dela (motivo `taxa`, R10). O resultado de
    /// futuros (margem, PnL) chega na R8.
    pub fn registrar_fill(&mut self, f: &Fill) -> Res<bool> {
        if f.qtd <= Decimal::ZERO || f.preco <= Decimal::ZERO || f.comissao < Decimal::ZERO {
            return Err(ErroArmazenamento::Invalida(
                "fill com quantidade ou preço ≤ 0, ou comissão negativa",
            ));
        }
        if [
            &f.venue,
            &f.conta,
            &f.id_negocio,
            &f.id_ordem,
            &f.ativo_comissao,
        ]
        .iter()
        .any(|s| s.trim().is_empty())
        {
            return Err(ErroArmazenamento::Invalida("fill com identificador vazio"));
        }
        if f.mercado == Mercado::Spot && !f.pnl_realizado.is_zero() {
            return Err(ErroArmazenamento::Invalida(
                "fill do spot com PnL realizado (só futuros têm)",
            ));
        }
        let agora = texto::instante(Utc::now());
        let amb = texto::ambiente(f.ambiente);
        let merc = texto::mercado(f.mercado);
        let simbolo = f.simbolo.to_string();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "INSERT INTO fills (venue, ambiente, conta, mercado, simbolo, id_negocio, id_ordem,
                 id_externo, lado, qtd, preco, comissao, ativo_comissao, em, registrado_em,
                 pnl_realizado)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT (venue, ambiente, conta, mercado, simbolo, id_negocio) DO NOTHING",
            params![
                f.venue,
                amb,
                f.conta,
                merc,
                simbolo,
                f.id_negocio,
                f.id_ordem,
                f.client_order_id.como_str(),
                texto::lado(f.lado),
                f.qtd.to_string(),
                f.preco.to_string(),
                f.comissao.to_string(),
                f.ativo_comissao,
                texto::instante(f.em),
                agora,
                f.pnl_realizado.to_string(),
            ],
        )?;
        if n == 0 {
            // Repetido: vale o primeiro gravado. Se os valores diferem, fica o alerta (R7b.D1).
            if registrar_divergencia(&tx, f, &agora)? {
                tx.commit()?;
            }
            return Ok(false);
        }
        let fill_id = tx.last_insert_rowid();
        let origem = format!(
            "fill/{}/{amb}/{}/{merc}/{simbolo}/{}",
            f.venue, f.conta, f.id_negocio
        );
        let lancar = |ativo: &str, motivo: &str, valor: Decimal| {
            tx.execute(
                "INSERT INTO lancamentos (origem, fill_id, venue, ambiente, conta, ativo, motivo,
                     valor, registrado_em) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    origem,
                    fill_id,
                    f.venue,
                    amb,
                    f.conta,
                    ativo,
                    motivo,
                    valor.to_string(),
                    agora
                ],
            )
        };
        if f.mercado == Mercado::Spot {
            let (base, cotacao) = match f.lado {
                LadoOrdem::Compra => (f.qtd, -(f.qtd * f.preco)),
                LadoOrdem::Venda => (-f.qtd, f.qtd * f.preco),
            };
            lancar(f.simbolo.base(), "negocio", base)?;
            lancar(f.simbolo.cotacao(), "negocio", cotacao)?;
        } else if !f.pnl_realizado.is_zero() {
            // Futuros: o negócio não move base nem cotação; o que muda o saldo de margem é o
            // PnL realizado que a corretora informa, na moeda de cotação (USDⓈ-M).
            lancar(f.simbolo.cotacao(), "pnl_realizado", f.pnl_realizado)?;
        }
        if f.comissao > Decimal::ZERO {
            lancar(&f.ativo_comissao, "taxa", -f.comissao)?;
        }
        converter_reserva(&tx, f, &agora)?;
        devolver_por_saida(&tx, f, &agora)?;
        tx.commit()?;
        Ok(true)
    }

    /// Fills da ordem com este client id, na ordem de registro. A chave inclui ambiente e
    /// mercado: demo e produção nunca se misturam.
    pub fn fills_da_ordem(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
        id: &ClientOrderId,
    ) -> Res<Vec<Fill>> {
        let mut st = self.conn.prepare(
            "SELECT venue, ambiente, conta, mercado, simbolo, id_negocio, id_ordem, id_externo,
                 lado, qtd, preco, comissao, ativo_comissao, em, pnl_realizado
             FROM fills WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4
                 AND id_externo = ?5 ORDER BY id",
        )?;
        let linhas = st.query_map(
            params![
                venue,
                texto::ambiente(ambiente),
                conta,
                texto::mercado(mercado),
                id.como_str()
            ],
            |r| {
                let mut c = Vec::with_capacity(15);
                for i in 0..15 {
                    c.push(r.get::<_, String>(i)?);
                }
                Ok(c)
            },
        )?;
        let mut v = Vec::new();
        for l in linhas {
            let c = l?;
            v.push(Fill {
                venue: c[0].clone(),
                ambiente: texto::ler_ambiente(&c[1])?,
                conta: c[2].clone(),
                mercado: texto::ler_mercado(&c[3])?,
                simbolo: texto::ler_simbolo(&c[4])?,
                id_negocio: c[5].clone(),
                id_ordem: c[6].clone(),
                client_order_id: ClientOrderId::novo(c[7].as_str())
                    .map_err(|e| ErroArmazenamento::Corrompido(e.to_string()))?,
                lado: texto::ler_lado(&c[8])?,
                qtd: texto::ler_decimal(&c[9])?,
                preco: texto::ler_decimal(&c[10])?,
                comissao: texto::ler_decimal(&c[11])?,
                ativo_comissao: c[12].clone(),
                pnl_realizado: texto::ler_decimal(&c[14])?,
                em: texto::ler_instante(&c[13])?,
            });
        }
        Ok(v)
    }

    pub fn total_fills(&self) -> Res<i64> {
        Ok(self
            .conn
            .query_row("SELECT COUNT(*) FROM fills", [], |r| r.get(0))?)
    }

    /// Todos os lançamentos, na ordem de registro.
    pub fn lancamentos(&self) -> Res<Vec<Lancamento>> {
        let mut st = self.conn.prepare(
            "SELECT origem, venue, ambiente, conta, ativo, motivo, valor
             FROM lancamentos ORDER BY id",
        )?;
        let linhas = st.query_map([], |r| {
            let mut c = Vec::with_capacity(7);
            for i in 0..7 {
                c.push(r.get::<_, String>(i)?);
            }
            Ok(c)
        })?;
        let mut v = Vec::new();
        for l in linhas {
            let c = l?;
            v.push(Lancamento {
                origem: c[0].clone(),
                venue: c[1].clone(),
                ambiente: texto::ler_ambiente(&c[2])?,
                conta: c[3].clone(),
                ativo: c[4].clone(),
                motivo: c[5].clone(),
                valor: texto::ler_decimal(&c[6])?,
            });
        }
        Ok(v)
    }

    /// Soma dos lançamentos de um ativo numa conta.
    pub fn saldo_lancado(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        ativo: &str,
    ) -> Res<Decimal> {
        Ok(self
            .lancamentos()?
            .into_iter()
            .filter(|l| {
                l.venue == venue && l.ambiente == ambiente && l.conta == conta && l.ativo == ativo
            })
            .map(|l| l.valor)
            .sum())
    }

    // --- reconciliação --------------------------------------------------------------------

    pub fn registrar_consulta(
        &mut self,
        d: &DecisionId,
        resultado: ResultadoConsulta,
        detalhe: &str,
        em: DateTime<Utc>,
    ) -> Res<()> {
        let n = self.conn.execute(
            "INSERT INTO consultas_reconciliacao (intencao_id, resultado, detalhe, em)
             SELECT id, ?1, ?2, ?3 FROM intencoes WHERE decision_id = ?4",
            params![
                resultado.texto(),
                detalhe,
                texto::instante(em),
                d.como_str()
            ],
        )?;
        if n == 1 {
            Ok(())
        } else {
            Err(ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()))
        }
    }

    /// Consultas da intenção, na ordem em que foram feitas.
    pub fn consultas(&self, d: &DecisionId) -> Res<Vec<Consulta>> {
        let mut st = self.conn.prepare(
            "SELECT c.resultado, c.em FROM consultas_reconciliacao c
             JOIN intencoes i ON i.id = c.intencao_id
             WHERE i.decision_id = ?1 ORDER BY c.id",
        )?;
        let linhas = st.query_map([d.como_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut v = Vec::new();
        for l in linhas {
            let (res, em) = l?;
            v.push(Consulta {
                resultado: ResultadoConsulta::ler(&res)?,
                em: texto::ler_instante(&em)?,
            });
        }
        Ok(v)
    }

    /// `EM_CONCILIACAO → REJEITADA` por comando do operador (R13): grava o comando (autor,
    /// motivo) e muda o estado na mesma transação. É o único caminho para essa transição.
    pub fn rejeitar_por_operador(
        &mut self,
        d: &DecisionId,
        comando: &ComandoOperador,
        em: DateTime<Utc>,
    ) -> Res<()> {
        if comando.autor.trim().is_empty() || comando.motivo.trim().is_empty() {
            return Err(ErroArmazenamento::Invalida(
                "comando do operador sem autor ou motivo",
            ));
        }
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let estado: Option<(i64, String)> = tx
            .query_row(
                "SELECT id, estado FROM intencoes WHERE decision_id = ?1",
                [d.como_str()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (id, estado) =
            estado.ok_or_else(|| ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()))?;
        if texto::ler_estado(&estado)? != EstadoOrdem::EmConciliacao {
            return Err(ErroArmazenamento::Invalida(
                "o operador só rejeita intenção em EM_CONCILIACAO",
            ));
        }
        tx.execute(
            "INSERT INTO comandos_operador (intencao_id, comando, autor, motivo, em)
             VALUES (?1, 'REJEITAR_EM_CONCILIACAO', ?2, ?3, ?4)",
            params![id, comando.autor, comando.motivo, texto::instante(em)],
        )?;
        mudar_estado(&tx, d, EstadoOrdem::Rejeitada, em, Origem::Operador)?;
        tx.commit()?;
        Ok(())
    }

    /// Comandos do operador gravados para a intenção.
    pub fn comandos_operador(&self, d: &DecisionId) -> Res<Vec<ComandoOperador>> {
        let mut st = self.conn.prepare(
            "SELECT c.autor, c.motivo FROM comandos_operador c
             JOIN intencoes i ON i.id = c.intencao_id
             WHERE i.decision_id = ?1 ORDER BY c.id",
        )?;
        let linhas = st.query_map([d.como_str()], |r| {
            Ok(ComandoOperador {
                autor: r.get(0)?,
                motivo: r.get(1)?,
            })
        })?;
        Ok(linhas.collect::<Result<_, _>>()?)
    }

    // --- liberação de venda manual (R7b.D2) -------------------------------------------------

    /// Contas (venue, ambiente, conta, mercado) com alguma intenção gravada, em ordem.
    pub fn contas_com_intencoes(&self) -> Res<Vec<(String, Ambiente, String, Mercado)>> {
        let mut st = self.conn.prepare(
            "SELECT DISTINCT venue, ambiente, conta, mercado FROM intencoes
             ORDER BY venue, ambiente, conta, mercado",
        )?;
        let linhas = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        linhas
            .into_iter()
            .map(|(v, a, c, m)| Ok((v, texto::ler_ambiente(&a)?, c, texto::ler_mercado(&m)?)))
            .collect()
    }

    /// Vendas manuais no símbolo feitas desde que a posição do robô abriu, com o que ainda não
    /// foi usado como prova. Sem posição do robô no símbolo, nada.
    pub fn vendas_manuais_livres(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
        simbolo: &Simbolo,
    ) -> Res<Vec<VendaManualLivre>> {
        let Some(p) = posicoes_abertas_em(&self.conn, venue, ambiente, conta, mercado)?
            .into_iter()
            .find(|p| &p.simbolo == simbolo && p.lado == Lado::Comprado)
        else {
            return Ok(Vec::new());
        };
        Ok(vendas_manuais_livres_em(
            &self.conn,
            venue,
            ambiente,
            conta,
            mercado,
            simbolo,
            p.aberta_em,
        )?
        .into_iter()
        .map(|(_, v)| v)
        .collect())
    }

    /// O operador libera `qtd` de uma posição do robô que foi vendida fora dele (R7b.D2). Numa
    /// transação só:
    /// - recusa sem autor ou motivo, com `qtd ≤ 0`, fora do spot, com ordem do robô sem
    ///   desfecho no símbolo, sem posição do robô, com `qtd` maior que a posição ou maior que
    ///   as vendas manuais ainda livres (as feitas desde que a posição abriu);
    /// - grava a liberação e as provas (das vendas mais antigas para as mais novas);
    /// - devolve ao orçamento o convertido na proporção de `qtd`, como uma saída do robô.
    ///
    /// Depois dela, [`Banco::posicoes_abertas`] já não conta `qtd`.
    pub fn liberar_venda_manual(
        &mut self,
        p: &PedidoLiberacao,
        em: DateTime<Utc>,
    ) -> Res<Liberacao> {
        let recusa = |m: String| Err(ErroArmazenamento::LiberacaoRecusada(m));
        if p.autor.trim().is_empty() || p.motivo.trim().is_empty() {
            return recusa("sem autor ou motivo".to_owned());
        }
        if p.qtd <= Decimal::ZERO {
            return recusa(format!("quantidade {} não é positiva", p.qtd));
        }
        if p.mercado != Mercado::Spot {
            return recusa("só spot (futuros chegam na R8)".to_owned());
        }
        let amb = texto::ambiente(p.ambiente);
        let merc = texto::mercado(p.mercado);
        let nome = p.simbolo.to_string();
        let agora = texto::instante(em);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let vivos = [
            EstadoOrdem::Preparada,
            EstadoOrdem::EmEnvio,
            EstadoOrdem::Aberta,
            EstadoOrdem::Parcial,
            EstadoOrdem::Incerta,
            EstadoOrdem::EmConciliacao,
        ]
        .map(EstadoOrdem::nome);
        let viva: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM intencoes WHERE venue = ?1 AND ambiente = ?2
                 AND conta = ?3 AND mercado = ?4 AND simbolo = ?5
                 AND estado IN (?6, ?7, ?8, ?9, ?10, ?11))",
            params![
                p.venue, amb, p.conta, merc, nome, vivos[0], vivos[1], vivos[2], vivos[3],
                vivos[4], vivos[5]
            ],
            |r| r.get(0),
        )?;
        if viva {
            return recusa(format!(
                "{nome} tem ordem do robô sem desfecho; espere o desfecho"
            ));
        }
        let Some(posicao) = posicoes_abertas_em(&tx, &p.venue, p.ambiente, &p.conta, p.mercado)?
            .into_iter()
            .find(|x| x.simbolo == p.simbolo)
        else {
            return recusa(format!("sem posição do robô em {nome}"));
        };
        if p.qtd > posicao.qtd {
            return recusa(format!(
                "{} é mais que a posição do robô em {nome} ({})",
                p.qtd, posicao.qtd
            ));
        }
        let livres = vendas_manuais_livres_em(
            &tx,
            &p.venue,
            p.ambiente,
            &p.conta,
            p.mercado,
            &p.simbolo,
            posicao.aberta_em,
        )?;
        let total: Decimal = livres.iter().map(|(_, v)| v.livre).sum();
        if p.qtd > total {
            return recusa(format!(
                "{} é mais que as vendas manuais ainda não liberadas em {nome} desde {} ({total})",
                p.qtd,
                texto::instante(posicao.aberta_em)
            ));
        }
        let devolvido = devolver_quantidade(
            &tx,
            &p.venue,
            amb,
            &p.conta,
            merc,
            &nome,
            LadoOrdem::Compra,
            p.qtd,
            &agora,
        )?;
        tx.execute(
            "INSERT INTO liberacoes (venue, ambiente, conta, mercado, simbolo, qtd,
                 orcamento_devolvido, autor, motivo, criada_em)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                p.venue,
                amb,
                p.conta,
                merc,
                nome,
                p.qtd.to_string(),
                devolvido.to_string(),
                p.autor,
                p.motivo,
                agora
            ],
        )?;
        let id = tx.last_insert_rowid();
        let mut falta = p.qtd;
        let mut provas = Vec::new();
        for (fill_id, v) in livres {
            if falta <= Decimal::ZERO {
                break;
            }
            let usada = v.livre.min(falta);
            if usada <= Decimal::ZERO {
                continue;
            }
            tx.execute(
                "INSERT INTO liberacao_fills (liberacao_id, fill_id, qtd) VALUES (?1, ?2, ?3)",
                params![id, fill_id, usada.to_string()],
            )?;
            provas.push((v.id_negocio, usada));
            falta -= usada;
        }
        tx.commit()?;
        Ok(Liberacao {
            simbolo: p.simbolo.clone(),
            qtd: p.qtd,
            orcamento_devolvido: devolvido,
            autor: p.autor.clone(),
            motivo: p.motivo.clone(),
            criada_em: em,
            provas,
        })
    }

    /// Liberações gravadas da conta, na ordem de gravação.
    pub fn liberacoes(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
    ) -> Res<Vec<Liberacao>> {
        let mut st = self.conn.prepare(
            "SELECT id, simbolo, qtd, orcamento_devolvido, autor, motivo, criada_em
             FROM liberacoes
             WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4 ORDER BY id",
        )?;
        let linhas = st
            .query_map(
                params![
                    venue,
                    texto::ambiente(ambiente),
                    conta,
                    texto::mercado(mercado)
                ],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        [
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                        ],
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut st = self.conn.prepare(
            "SELECT f.id_negocio, lf.qtd FROM liberacao_fills lf JOIN fills f ON f.id = lf.fill_id
             WHERE lf.liberacao_id = ?1 ORDER BY f.id",
        )?;
        let mut v = Vec::with_capacity(linhas.len());
        for (id, c) in linhas {
            let provas = st
                .query_map([id], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .map(|(n, q)| Ok((n, texto::ler_decimal(&q)?)))
                .collect::<Res<Vec<_>>>()?;
            v.push(Liberacao {
                simbolo: texto::ler_simbolo(&c[0])?,
                qtd: texto::ler_decimal(&c[1])?,
                orcamento_devolvido: texto::ler_decimal(&c[2])?,
                autor: c[3].clone(),
                motivo: c[4].clone(),
                criada_em: texto::ler_instante(&c[5])?,
                provas,
            });
        }
        Ok(v)
    }

    /// Há intenção em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO` neste símbolo da conta? Se
    /// houver, novas entradas no símbolo ficam bloqueadas (R13, R16).
    pub fn simbolo_bloqueado(
        &self,
        venue: &str,
        ambiente: Ambiente,
        conta: &str,
        mercado: Mercado,
        simbolo: &Simbolo,
    ) -> Res<bool> {
        simbolo_pendente(&self.conn, venue, ambiente, conta, mercado, simbolo, None)
    }

    // --- cursores --------------------------------------------------------------------------

    pub fn cursor(&self, chave: &str) -> Res<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT valor FROM cursores WHERE chave = ?1",
                [chave],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn gravar_cursor(&mut self, chave: &str, valor: &str, em: DateTime<Utc>) -> Res<()> {
        self.conn.execute(
            "INSERT INTO cursores (chave, valor, atualizado_em) VALUES (?1, ?2, ?3)
             ON CONFLICT (chave) DO UPDATE SET valor = excluded.valor,
                 atualizado_em = excluded.atualizado_em",
            params![chave, valor, texto::instante(em)],
        )?;
        Ok(())
    }

    // --- divergências de fill (R7b.D1) -------------------------------------------------------

    /// Quantas divergências de fill estão gravadas (o laço compara antes e depois do ciclo).
    pub fn total_divergencias_fill(&self) -> Res<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM divergencias_fill", [], |r| r.get(0))?;
        Ok(u64::try_from(n).unwrap_or(0))
    }

    /// Divergências de fill a partir da `n`-ésima (0 = todas), na ordem de registro.
    pub fn divergencias_fill_desde(&self, n: u64) -> Res<Vec<DivergenciaFill>> {
        let mut st = self.conn.prepare(
            "SELECT f.venue, f.ambiente, f.conta, f.mercado, f.simbolo, f.id_negocio,
                 f.id_externo, f.lado, f.qtd, f.preco, f.comissao, f.ativo_comissao,
                 f.pnl_realizado,
                 d.id_externo, d.lado, d.qtd, d.preco, d.comissao, d.ativo_comissao,
                 d.pnl_realizado, d.registrado_em
             FROM divergencias_fill d JOIN fills f ON f.id = d.fill_id
             ORDER BY d.id LIMIT -1 OFFSET ?1",
        )?;
        let linhas = st
            .query_map([i64::try_from(n).unwrap_or(i64::MAX)], |r| {
                (0..21)
                    .map(|i| r.get::<_, String>(i))
                    .collect::<Result<Vec<_>, _>>()
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let valores = |c: &[String]| -> Res<ValoresFill> {
            Ok(ValoresFill {
                client_order_id: c[0].clone(),
                lado: texto::ler_lado(&c[1])?,
                qtd: texto::ler_decimal(&c[2])?,
                preco: texto::ler_decimal(&c[3])?,
                comissao: texto::ler_decimal(&c[4])?,
                ativo_comissao: c[5].clone(),
                pnl_realizado: texto::ler_decimal(&c[6])?,
            })
        };
        linhas
            .iter()
            .map(|c| {
                Ok(DivergenciaFill {
                    venue: c[0].clone(),
                    ambiente: texto::ler_ambiente(&c[1])?,
                    conta: c[2].clone(),
                    mercado: texto::ler_mercado(&c[3])?,
                    simbolo: texto::ler_simbolo(&c[4])?,
                    id_negocio: c[5].clone(),
                    gravado: valores(&c[6..13])?,
                    recebido: valores(&c[13..20])?,
                    registrada_em: texto::ler_instante(&c[20])?,
                })
            })
            .collect()
    }

    // --- importação do robô Python (R7.D4) ---------------------------------------------------

    /// Importa as posições de um arquivo do Python numa transação só: tudo ou nada.
    ///
    /// Cada posição vira uma entrada do robô já `PREENCHIDA` (client id `imp-<n>-<i>`, nunca
    /// enviado), com stop e alvo, um fill de importação na quantidade e no preço de entrada e uma
    /// reserva `CONVERTIDA` de `qtd × entrada` na cotação: a posição ocupa orçamento até a venda,
    /// como as do robô. Com `caixa` (paper), lança no razão a posição e o ajuste do caixa.
    ///
    /// Recusa (sem gravar nada) se o robô já tem intenção em algum símbolo do arquivo nesta
    /// conta, ou se os dados são inválidos. O mesmo arquivo de novo não muda nada.
    pub fn importar_posicoes(&mut self, imp: &Importacao) -> Res<ResultadoImportacao> {
        let recusa = |m: String| ErroArmazenamento::ImportacaoRecusada(m);
        if [&imp.venue, &imp.conta, &imp.arquivo]
            .iter()
            .any(|s| s.trim().is_empty())
        {
            return Err(recusa("venue, conta ou arquivo vazios".into()));
        }
        if imp.sha256.len() != 64
            || !imp
                .sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(recusa("sha256 inválido".into()));
        }
        let mut vistos = std::collections::BTreeSet::new();
        for p in &imp.posicoes {
            let s = p.simbolo.to_string();
            if p.qtd <= Decimal::ZERO
                || p.entrada <= Decimal::ZERO
                || p.protecao.stop <= Decimal::ZERO
                || p.protecao.alvo.is_some_and(|a| a <= Decimal::ZERO)
            {
                return Err(recusa(format!(
                    "{s}: quantidade, entrada, stop e alvo devem ser maiores que zero"
                )));
            }
            if !vistos.insert(s.clone()) {
                return Err(recusa(format!("{s} aparece duas vezes")));
            }
        }
        if let Some((_, cap)) = imp.base_do_dia
            && cap < Decimal::ZERO
        {
            return Err(recusa("base do dia negativa".into()));
        }
        let amb = texto::ambiente(imp.ambiente);
        let merc = texto::mercado(Mercado::Spot);
        let agora = texto::instante(imp.em);
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let anterior: Option<(String, String)> = tx
            .query_row(
                "SELECT sha256, em FROM importacoes
                 WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4
                   AND arquivo = ?5",
                params![imp.venue, amb, imp.conta, merc, imp.arquivo],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((sha, em)) = anterior {
            let em = texto::ler_instante(&em)?;
            return Ok(if sha == imp.sha256 {
                ResultadoImportacao::JaImportada { em }
            } else {
                ResultadoImportacao::ArquivoMudou { em }
            });
        }
        for p in &imp.posicoes {
            let ja: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM intencoes WHERE venue = ?1 AND ambiente = ?2
                     AND conta = ?3 AND mercado = ?4 AND simbolo = ?5)",
                params![imp.venue, amb, imp.conta, merc, p.simbolo.to_string()],
                |r| r.get(0),
            )?;
            if ja {
                return Err(recusa(format!(
                    "o robô já tem intenções em {} nesta conta; nada foi importado",
                    p.simbolo
                )));
            }
        }
        tx.execute(
            "INSERT INTO importacoes (venue, ambiente, conta, mercado, arquivo, sha256, posicoes,
                 em) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                imp.venue,
                amb,
                imp.conta,
                merc,
                imp.arquivo,
                imp.sha256,
                i64::try_from(imp.posicoes.len()).map_err(|_| recusa("posições demais".into()))?,
                agora
            ],
        )?;
        let imp_id = tx.last_insert_rowid();
        for (n, p) in imp.posicoes.iter().enumerate() {
            let simbolo = p.simbolo.to_string();
            let did = DecisionId::novo(format!("importacao/{imp_id}/{simbolo}"))?;
            let cid = ClientOrderId::novo(format!("imp-{imp_id}-{n}"))?;
            let aberta = texto::instante(p.aberta_em);
            let valor = p
                .qtd
                .checked_mul(p.entrada)
                .ok_or_else(|| recusa(format!("{simbolo}: qtd × entrada fora do alcance")))?;
            tx.execute(
                "INSERT INTO intencoes (decision_id, venue, ambiente, conta, mercado, simbolo,
                     lado, tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo,
                     id_externo, estado, criada_em, atualizada_em, entrada)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'compra', 'mercado', NULL, ?7, 0,
                     'importacao-python', ?8, ?9, 'PREENCHIDA', ?10, ?11, 1)",
                params![
                    did.como_str(),
                    imp.venue,
                    amb,
                    imp.conta,
                    merc,
                    simbolo,
                    p.qtd.to_string(),
                    TIPO_CLIENT_ORDER_ID,
                    cid.como_str(),
                    aberta,
                    agora
                ],
            )?;
            let intencao_id = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO intencoes_importadas (intencao_id, importacao_id) VALUES (?1, ?2)",
                params![intencao_id, imp_id],
            )?;
            tx.execute(
                "INSERT INTO protecoes (intencao_id, stop, alvo) VALUES (?1, ?2, ?3)",
                params![
                    intencao_id,
                    p.protecao.stop.to_string(),
                    p.protecao.alvo.map(|a| a.to_string())
                ],
            )?;
            tx.execute(
                "INSERT INTO reservas (intencao_id, venue, ambiente, conta, ativo, valor,
                     convertido, estado, criada_em, atualizada_em)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, 'CONVERTIDA', ?7, ?7)",
                params![
                    intencao_id,
                    imp.venue,
                    amb,
                    imp.conta,
                    p.simbolo.cotacao(),
                    valor.to_string(),
                    agora
                ],
            )?;
            let negocio = format!("importacao-{imp_id}-{n}");
            tx.execute(
                "INSERT INTO fills (venue, ambiente, conta, mercado, simbolo, id_negocio,
                     id_ordem, id_externo, lado, qtd, preco, comissao, ativo_comissao, em,
                     registrado_em)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, 'compra', ?8, ?9, '0', ?10, ?11, ?12)",
                params![
                    imp.venue,
                    amb,
                    imp.conta,
                    merc,
                    simbolo,
                    negocio,
                    cid.como_str(),
                    p.qtd.to_string(),
                    p.entrada.to_string(),
                    p.simbolo.cotacao(),
                    aberta,
                    agora
                ],
            )?;
            if imp.caixa.is_some() {
                let origem = format!("importacao/{imp_id}/{simbolo}");
                for (ativo, v) in [(p.simbolo.base(), p.qtd), (p.simbolo.cotacao(), -valor)] {
                    tx.execute(
                        "INSERT INTO lancamentos (origem, venue, ambiente, conta, ativo, motivo,
                             valor, registrado_em) VALUES (?1, ?2, ?3, ?4, ?5, 'ajuste', ?6, ?7)",
                        params![
                            origem,
                            imp.venue,
                            amb,
                            imp.conta,
                            ativo,
                            v.to_string(),
                            agora
                        ],
                    )?;
                }
            }
        }
        if let Some(c) = &imp.caixa
            && !c.ajuste.is_zero()
        {
            tx.execute(
                "INSERT INTO lancamentos (origem, venue, ambiente, conta, ativo, motivo, valor,
                     registrado_em) VALUES (?1, ?2, ?3, ?4, ?5, 'ajuste', ?6, ?7)",
                params![
                    format!("importacao/{imp_id}/caixa"),
                    imp.venue,
                    amb,
                    imp.conta,
                    c.ativo,
                    c.ajuste.to_string(),
                    agora
                ],
            )?;
        }
        if let Some((dia, cap)) = imp.base_do_dia {
            let dia_txt = dia.format("%Y-%m-%d").to_string();
            let ja: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM dias_risco WHERE venue = ?1 AND ambiente = ?2
                     AND conta = ?3 AND dia >= ?4)",
                params![imp.venue, amb, imp.conta, dia_txt],
                |r| r.get(0),
            )?;
            if !ja {
                tx.execute(
                    "INSERT INTO dias_risco (venue, ambiente, conta, dia, capital_inicio,
                         gravado_em) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![imp.venue, amb, imp.conta, dia_txt, cap.to_string(), agora],
                )?;
            }
        }
        tx.commit()?;
        Ok(ResultadoImportacao::Importada {
            posicoes: imp.posicoes.len(),
        })
    }

    /// Conexão crua, só para testes que precisam burlar a API e provar os gatilhos.
    #[cfg(test)]
    pub(crate) fn conexao(&self) -> &Connection {
        &self.conn
    }
}

const SELECT_INTENCAO: &str = "SELECT id, decision_id, venue, ambiente, conta, mercado, simbolo,
    lado, tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo,
    estado, criada_em, atualizada_em FROM intencoes";

/// A intenção da decisão com o id da linha e a marca de entrada, lida na conexão (ou transação)
/// dada.
fn ler_intencao_tx(conn: &Connection, d: &DecisionId) -> Res<Option<(i64, bool, IntencaoGravada)>> {
    let achada = conn
        .query_row(
            &format!("{SELECT_INTENCAO} WHERE decision_id = ?1"),
            [d.como_str()],
            |r| Ok((r.get::<_, i64>("id")?, ler_intencao(r))),
        )
        .optional()?;
    let Some((id, i)) = achada else {
        return Ok(None);
    };
    let entrada: bool =
        conn.query_row("SELECT entrada FROM intencoes WHERE id = ?1", [id], |r| {
            r.get(0)
        })?;
    Ok(Some((id, entrada, i?)))
}

/// Monta a intenção de uma linha de `SELECT_INTENCAO`. Erro de leitura da coluna vem como
/// `Err` externo (rusqlite); dado inválido vem como `Err` interno (`Corrompido`).
fn ler_intencao(r: &Row<'_>) -> Res<IntencaoGravada> {
    let s = |c: &str| -> Res<String> { Ok(r.get::<_, String>(c)?) };
    let tipo = s("tipo")?;
    let disparo: Option<String> = r.get("disparo")?;
    let tipo = match (tipo.as_str(), disparo) {
        ("mercado", None) => TipoOrdem::Mercado,
        ("stop_mercado", Some(d)) => TipoOrdem::StopMercado {
            disparo: texto::ler_decimal(&d)?,
        },
        (t, _) => return Err(ErroArmazenamento::Corrompido(format!("tipo: {t:?}"))),
    };
    if s("tipo_id_externo")? != TIPO_CLIENT_ORDER_ID {
        return Err(ErroArmazenamento::Corrompido(
            "intenção com id externo que não é client_order_id".to_owned(),
        ));
    }
    let corrompido = |e: ErroDominio| ErroArmazenamento::Corrompido(e.to_string());
    let n = NovaIntencao {
        decision_id: DecisionId::novo(s("decision_id")?).map_err(corrompido)?,
        client_order_id: ClientOrderId::novo(s("id_externo")?).map_err(corrompido)?,
        ambiente: texto::ler_ambiente(&s("ambiente")?)?,
        conta: s("conta")?,
        mercado: texto::ler_mercado(&s("mercado")?)?,
        simbolo: texto::ler_simbolo(&s("simbolo")?)?,
        lado: texto::ler_lado(&s("lado")?)?,
        tipo,
        qtd: texto::ler_decimal(&s("qtd")?)?,
        reduzir_apenas: r.get::<_, bool>("reduzir_apenas")?,
        versao_politica: s("versao_politica")?,
        criada_em: texto::ler_instante(&s("criada_em")?)?,
    };
    let estado = texto::ler_estado(&s("estado")?)?;
    Ok(IntencaoGravada {
        venue: s("venue")?,
        intencao: Intencao::restaurar(n, estado).map_err(corrompido)?,
        atualizada_em: texto::ler_instante(&s("atualizada_em")?)?,
    })
}

fn ler_ordem(conn: &Connection, intencao_id: i64) -> Res<Option<OrdemGravada>> {
    let r = conn
        .query_row(
            "SELECT id_ordem_corretora, qtd_executada, atualizada_em FROM ordens
             WHERE intencao_id = ?1",
            [intencao_id],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    r.map(|(id, qtd, em)| {
        Ok(OrdemGravada {
            id_ordem_corretora: id,
            qtd_executada: texto::ler_decimal(&qtd)?,
            atualizada_em: texto::ler_instante(&em)?,
        })
    })
    .transpose()
}

/// Estados de resultado desconhecido que bloqueiam entradas no símbolo (R16).
const ESTADOS_QUE_BLOQUEIAM: [EstadoOrdem; 3] = [
    EstadoOrdem::EmEnvio,
    EstadoOrdem::Incerta,
    EstadoOrdem::EmConciliacao,
];

fn simbolo_pendente(
    conn: &Connection,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    mercado: Mercado,
    simbolo: &Simbolo,
    exceto: Option<&DecisionId>,
) -> Res<bool> {
    let [a, b, c] = ESTADOS_QUE_BLOQUEIAM.map(EstadoOrdem::nome);
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM intencoes WHERE venue = ?1 AND ambiente = ?2
             AND conta = ?3 AND mercado = ?4 AND simbolo = ?5 AND estado IN (?6, ?7, ?8)
             AND decision_id IS NOT ?9)",
        params![
            venue,
            texto::ambiente(ambiente),
            conta,
            texto::mercado(mercado),
            simbolo.to_string(),
            a,
            b,
            c,
            exceto.map(DecisionId::como_str),
        ],
        |r| r.get(0),
    )?)
}

/// Quem pede a mudança de estado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origem {
    Sistema,
    Operador,
    /// Descarte de `PREPARADA` velha (R17), com motivo gravado em `descartes`.
    Descarte,
}

/// Lê o estado, valida pelo domínio e grava (com `WHERE estado = antigo`). Devolve o id da
/// intenção e a transição. Deve rodar dentro de uma transação `IMMEDIATE`.
fn mudar_estado(
    conn: &Connection,
    d: &DecisionId,
    para: EstadoOrdem,
    em: DateTime<Utc>,
    origem: Origem,
) -> Res<(i64, Transicao)> {
    let (id, atual): (i64, String) = conn
        .query_row(
            "SELECT id, estado FROM intencoes WHERE decision_id = ?1",
            [d.como_str()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| ErroArmazenamento::NaoEncontrada(d.como_str().to_owned()))?;
    let atual = texto::ler_estado(&atual)?;
    if (atual == EstadoOrdem::Preparada && para == EstadoOrdem::Cancelada)
        != (origem == Origem::Descarte)
    {
        return Err(ErroArmazenamento::Invalida(
            "PREPARADA → CANCELADA só por descartar_preparada, e o descarte só faz isso (R17)",
        ));
    }
    if atual == EstadoOrdem::EmConciliacao
        && para == EstadoOrdem::Rejeitada
        && origem != Origem::Operador
    {
        return Err(ErroArmazenamento::Invalida(
            "EM_CONCILIACAO → REJEITADA só por comando do operador (R13)",
        ));
    }
    let t = atual.validar(para)?;
    if let Transicao::Mudou { de, para } = t {
        let n = conn.execute(
            "UPDATE intencoes SET estado = ?1, atualizada_em = ?2
             WHERE id = ?3 AND estado = ?4",
            params![para.nome(), texto::instante(em), id, de.nome()],
        )?;
        if n != 1 {
            return Err(ErroArmazenamento::Invalida(
                "estado mudou durante a transação",
            ));
        }
        if para.e_terminal() {
            encerrar_reserva(conn, id, para, em)?;
        }
    }
    Ok((id, t))
}

/// Compara o fill repetido com o gravado (mesma chave) e grava a divergência, uma vez por versão
/// recebida. Valores comparados como números (`0.50` = `0.5`). Devolve se gravou algo.
fn registrar_divergencia(conn: &Connection, f: &Fill, agora: &str) -> Res<bool> {
    type Linha = (i64, String, String, String, String, String, String, String);
    let gravado: Option<Linha> = conn
        .query_row(
            "SELECT id, id_externo, lado, qtd, preco, comissao, ativo_comissao, pnl_realizado
             FROM fills
             WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4 AND simbolo = ?5
               AND id_negocio = ?6",
            params![
                f.venue,
                texto::ambiente(f.ambiente),
                f.conta,
                texto::mercado(f.mercado),
                f.simbolo.to_string(),
                f.id_negocio
            ],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .optional()?;
    let Some((id, cid, lado, qtd, preco, comissao, ativo, pnl)) = gravado else {
        return Ok(false);
    };
    let igual = cid == f.client_order_id.como_str()
        && texto::ler_lado(&lado)? == f.lado
        && texto::ler_decimal(&qtd)? == f.qtd
        && texto::ler_decimal(&preco)? == f.preco
        && texto::ler_decimal(&comissao)? == f.comissao
        && ativo == f.ativo_comissao
        && texto::ler_decimal(&pnl)? == f.pnl_realizado;
    if igual {
        return Ok(false);
    }
    let n = conn.execute(
        "INSERT INTO divergencias_fill (fill_id, id_externo, lado, qtd, preco, comissao,
             ativo_comissao, registrado_em, pnl_realizado)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT DO NOTHING",
        params![
            id,
            f.client_order_id.como_str(),
            texto::lado(f.lado),
            f.qtd.normalize().to_string(),
            f.preco.normalize().to_string(),
            f.comissao.normalize().to_string(),
            f.ativo_comissao,
            agora,
            f.pnl_realizado.normalize().to_string()
        ],
    )?;
    Ok(n > 0)
}

/// Grava a intenção (sem reserva nem proteção) e devolve o id da linha. `entrada` marca as
/// entradas, que abrem posição.
fn gravar_intencao(conn: &Connection, venue: &str, i: &Intencao, entrada: bool) -> Res<i64> {
    let (tipo, disparo) = match i.tipo() {
        TipoOrdem::Mercado => ("mercado", None),
        TipoOrdem::StopMercado { disparo } => ("stop_mercado", Some(disparo.to_string())),
    };
    conn.execute(
        "INSERT INTO intencoes (decision_id, venue, ambiente, conta, mercado, simbolo, lado,
             tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo,
             estado, criada_em, atualizada_em, entrada)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?16,
             ?17)",
        params![
            i.decision_id().como_str(),
            venue,
            texto::ambiente(i.ambiente()),
            i.conta(),
            texto::mercado(i.mercado()),
            i.simbolo().to_string(),
            texto::lado(i.lado()),
            tipo,
            disparo,
            i.qtd().to_string(),
            i.reduzir_apenas(),
            i.versao_politica(),
            TIPO_CLIENT_ORDER_ID,
            i.client_order_id().como_str(),
            i.estado().nome(),
            texto::instante(i.criada_em()),
            entrada,
        ],
    )
    .map_err(|e| {
        duplicada(e, || {
            format!(
                "intenção {} / client id {}",
                i.decision_id().como_str(),
                i.client_order_id().como_str()
            )
        })
    })?;
    Ok(conn.last_insert_rowid())
}

/// Para chamadas sem decisão de risco (o tipo da closure que nunca roda).
type DecisaoNenhuma = fn(&ExposicaoReservada) -> Result<(), std::convert::Infallible>;
const SEM_DECISAO: Option<DecisaoNenhuma> = None;

fn sem_recusa(r: Result<(), std::convert::Infallible>) {
    match r {
        Ok(()) => {}
        Err(nunca) => match nunca {},
    }
}

fn estouro() -> ErroArmazenamento {
    ErroArmazenamento::Corrompido("soma de reservas fora do alcance do Decimal".into())
}

fn exposicao_reservada(
    conn: &Connection,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    ativo: &str,
) -> Res<ExposicaoReservada> {
    // LIBERADA não compromete nada (liberado = valor, nada convertido).
    let mut st = conn.prepare(
        "SELECT ativo, valor, liberado, devolvido, estado FROM reservas
         WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3
           AND estado IN ('ATIVA', 'CONVERTIDA')",
    )?;
    let linhas = st.query_map(params![venue, texto::ambiente(ambiente), conta], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
        ))
    })?;
    let mut e = ExposicaoReservada {
        reservado: Decimal::ZERO,
        reservas_ativas: 0,
    };
    for l in linhas {
        let (a, valor, liberado, devolvido, estado) = l?;
        if estado == "ATIVA" {
            e.reservas_ativas = e.reservas_ativas.saturating_add(1);
        }
        if a == ativo {
            let comprometido = texto::ler_decimal(&valor)?
                - texto::ler_decimal(&liberado)?
                - texto::ler_decimal(&devolvido)?;
            e.reservado = e.reservado.checked_add(comprometido).ok_or_else(estouro)?;
        }
    }
    Ok(e)
}

/// Depois de um fill novo: converte a parte da reserva proporcional ao executado da ordem
/// (soma dos fills gravados com o mesmo client id), sem passar do valor. Reserva já encerrada
/// não muda (o fill e os lançamentos continuam gravados): o `SELECT` só pega a `ATIVA`, na
/// mesma transação do `UPDATE`, e o gatilho `reservas_encerradas_imutaveis` é a defesa.
fn converter_reserva(conn: &Connection, f: &Fill, agora: &str) -> Res<()> {
    let amb = texto::ambiente(f.ambiente);
    let merc = texto::mercado(f.mercado);
    let simbolo = f.simbolo.to_string();
    let alvo: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT r.id, r.valor, r.convertido, i.qtd
             FROM reservas r JOIN intencoes i ON i.id = r.intencao_id
             WHERE i.venue = ?1 AND i.ambiente = ?2 AND i.conta = ?3 AND i.mercado = ?4
               AND i.simbolo = ?5 AND i.tipo_id_externo = ?6 AND i.id_externo = ?7
               AND r.estado = 'ATIVA'",
            params![
                f.venue,
                amb,
                f.conta,
                merc,
                simbolo,
                TIPO_CLIENT_ORDER_ID,
                f.client_order_id.como_str()
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    // `liberado` só muda no encerramento, que tira a reserva de `ATIVA`: aqui é sempre 0, e o
    // teto da conversão é o próprio valor (executado limitado à quantidade da intenção).
    let Some((id, valor, convertido, qtd)) = alvo else {
        return Ok(());
    };
    let (valor, convertido, qtd) = (
        texto::ler_decimal(&valor)?,
        texto::ler_decimal(&convertido)?,
        texto::ler_decimal(&qtd)?,
    );
    if qtd <= Decimal::ZERO {
        return Err(ErroArmazenamento::Corrompido(format!(
            "intenção com quantidade {qtd}"
        )));
    }
    let mut st = conn.prepare(
        "SELECT qtd FROM fills WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3
         AND mercado = ?4 AND simbolo = ?5 AND id_externo = ?6",
    )?;
    let linhas = st.query_map(
        params![
            f.venue,
            amb,
            f.conta,
            merc,
            simbolo,
            f.client_order_id.como_str()
        ],
        |r| r.get::<_, String>(0),
    )?;
    let mut executado = Decimal::ZERO;
    for l in linhas {
        executado = executado
            .checked_add(texto::ler_decimal(&l?)?)
            .ok_or_else(estouro)?;
    }
    let proporcional = valor
        .checked_mul(executado.min(qtd))
        .and_then(|x| x.checked_div(qtd))
        .ok_or_else(estouro)?;
    if proporcional > convertido {
        conn.execute(
            "UPDATE reservas SET convertido = ?1, atualizada_em = ?2 WHERE id = ?3",
            params![proporcional.to_string(), agora, id],
        )?;
    }
    Ok(())
}

/// Vendas manuais (fill de venda sem intenção do robô) do símbolo feitas a partir de `desde`,
/// das mais antigas para as mais novas, com o id do fill e o que ainda não foi usado como prova.
fn vendas_manuais_livres_em(
    conn: &Connection,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    mercado: Mercado,
    simbolo: &Simbolo,
    desde: DateTime<Utc>,
) -> Res<Vec<(i64, VendaManualLivre)>> {
    let mut st = conn.prepare(
        "SELECT f.id, f.id_negocio, f.qtd, f.em,
             (SELECT group_concat(lf.qtd, ' ') FROM liberacao_fills lf WHERE lf.fill_id = f.id)
         FROM fills f
         WHERE f.venue = ?1 AND f.ambiente = ?2 AND f.conta = ?3 AND f.mercado = ?4
           AND f.simbolo = ?5 AND f.lado = 'venda'
           AND NOT EXISTS (SELECT 1 FROM intencoes i
                           WHERE i.venue = f.venue AND i.ambiente = f.ambiente
                             AND i.conta = f.conta AND i.mercado = f.mercado
                             AND i.simbolo = f.simbolo AND i.tipo_id_externo = ?6
                             AND i.id_externo = f.id_externo)
         ORDER BY f.id",
    )?;
    let linhas = st
        .query_map(
            params![
                venue,
                texto::ambiente(ambiente),
                conta,
                texto::mercado(mercado),
                simbolo.to_string(),
                TIPO_CLIENT_ORDER_ID
            ],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let mut v = Vec::new();
    for (id, id_negocio, qtd, em, usadas) in linhas {
        let em = texto::ler_instante(&em)?;
        if em < desde {
            continue;
        }
        let qtd = texto::ler_decimal(&qtd)?;
        let mut usado = Decimal::ZERO;
        for u in usadas.as_deref().unwrap_or("").split_whitespace() {
            usado += texto::ler_decimal(u)?;
        }
        v.push((
            id,
            VendaManualLivre {
                id_negocio,
                em,
                qtd,
                livre: qtd - usado,
            },
        ));
    }
    Ok(v)
}

/// Corpo de [`Banco::posicoes_abertas`], para rodar também dentro de uma transação.
fn posicoes_abertas_em(
    conn: &Connection,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    mercado: Mercado,
) -> Res<Vec<PosicaoAberta>> {
    let amb = texto::ambiente(ambiente);
    let merc = texto::mercado(mercado);
    let mut st = conn.prepare(
        "SELECT f.simbolo, f.lado, f.qtd, f.preco, f.comissao, f.ativo_comissao,
             f.id_externo, f.em
         FROM fills f
         WHERE f.venue = ?1 AND f.ambiente = ?2 AND f.conta = ?3 AND f.mercado = ?4
           AND EXISTS (SELECT 1 FROM intencoes i
                       WHERE i.venue = f.venue AND i.ambiente = f.ambiente
                         AND i.conta = f.conta AND i.mercado = f.mercado
                         AND i.simbolo = f.simbolo AND i.tipo_id_externo = ?5
                         AND i.id_externo = f.id_externo)
         ORDER BY f.id",
    )?;
    let linhas = st
        .query_map(
            params![venue, amb, conta, merc, TIPO_CLIENT_ORDER_ID],
            |r| {
                Ok([
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                ])
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    // símbolo → (qtd líquida, fills por client id: Σqtd, Σqtd×preço, primeiro instante)
    type PorOrdem = std::collections::HashMap<String, (Decimal, Decimal, DateTime<Utc>)>;
    let mut por_simbolo: std::collections::BTreeMap<String, (Simbolo, Decimal, PorOrdem)> =
        std::collections::BTreeMap::new();
    for c in &linhas {
        let simbolo = texto::ler_simbolo(&c[0])?;
        let lado = texto::ler_lado(&c[1])?;
        let qtd = texto::ler_decimal(&c[2])?;
        let preco = texto::ler_decimal(&c[3])?;
        let comissao = texto::ler_decimal(&c[4])?;
        let em = texto::ler_instante(&c[7])?;
        // Futuros: a comissão sai da margem e nunca muda o tamanho da posição.
        let base_paga = mercado == Mercado::Spot && c[5] == simbolo.base();
        let e = por_simbolo
            .entry(c[0].clone())
            .or_insert_with(|| (simbolo, Decimal::ZERO, PorOrdem::new()));
        match lado {
            LadoOrdem::Compra => e.1 += qtd,
            LadoOrdem::Venda => e.1 -= qtd,
        }
        if base_paga {
            e.1 -= comissao;
        }
        let o =
            e.2.entry(c[6].clone())
                .or_insert((Decimal::ZERO, Decimal::ZERO, em));
        o.0 += qtd;
        o.1 += qtd * preco;
    }
    let mut st = conn.prepare(
        "SELECT i.decision_id, i.simbolo, i.id_externo, p.stop, p.alvo, i.lado
         FROM intencoes i LEFT JOIN protecoes p ON p.intencao_id = i.id
         WHERE i.venue = ?1 AND i.ambiente = ?2 AND i.conta = ?3 AND i.mercado = ?4
           AND i.entrada = 1
         ORDER BY i.id DESC",
    )?;
    let entradas = st
        .query_map(params![venue, amb, conta, merc], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    // R7b.D2: o que o operador liberou (vendido fora do robô) sai da posição.
    let mut st = conn.prepare(
        "SELECT simbolo, qtd FROM liberacoes
         WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4",
    )?;
    let liberadas = st
        .query_map(params![venue, amb, conta, merc], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (nome, qtd) in &liberadas {
        if let Some(e) = por_simbolo.get_mut(nome) {
            e.1 -= texto::ler_decimal(qtd)?;
        }
    }
    let mut abertas = Vec::new();
    for (nome, (simbolo, liquida, por_ordem)) in por_simbolo {
        // Saldo líquido positivo = comprada; negativo = vendida, que só existe em futuros (no
        // spot é venda manual além da posição do robô, que não conta).
        let (lado, qtd) = if liquida > Decimal::ZERO {
            (Lado::Comprado, liquida)
        } else if liquida < Decimal::ZERO && mercado.permite_vendido() {
            (Lado::Vendido, -liquida)
        } else {
            continue;
        };
        let lado_entrada = texto::lado(lado.ordem_abertura());
        let achada = entradas
            .iter()
            .filter(|e| e.1 == nome && e.5 == lado_entrada)
            .find_map(|e| por_ordem.get(&e.2).map(|o| (e, o)));
        let Some(((did, _, _, stop, alvo, _), (soma_qtd, soma_valor, primeiro))) = achada else {
            continue;
        };
        let protecao = match stop {
            Some(s) => Some(Protecao {
                stop: texto::ler_decimal(s)?,
                alvo: alvo.as_deref().map(texto::ler_decimal).transpose()?,
            }),
            None => None,
        };
        abertas.push(PosicaoAberta {
            simbolo,
            lado,
            qtd,
            decision_id_entrada: DecisionId::novo(did.clone())?,
            entrada: *soma_valor / *soma_qtd,
            aberta_em: *primeiro,
            protecao,
        });
    }
    Ok(abertas)
}

/// Depois de um fill novo de **saída ou stop do robô** (intenção com `entrada = 0`): devolve
/// ao orçamento o convertido das entradas no lado oposto (mesmo símbolo, venue, ambiente, conta
/// e mercado), na proporção da quantidade encerrada, das mais antigas para as mais novas
/// (SPEC-002 P7). Fill sem intenção do robô (operação manual) não devolve nada: o orçamento
/// fica comprometido, que é o lado seguro. Saída maior que as posições do robô devolve tudo, e
/// o excesso não conta.
fn devolver_por_saida(conn: &Connection, f: &Fill, agora: &str) -> Res<()> {
    let amb = texto::ambiente(f.ambiente);
    let merc = texto::mercado(f.mercado);
    let simbolo = f.simbolo.to_string();
    let entrada: Option<bool> = conn
        .query_row(
            "SELECT entrada FROM intencoes
             WHERE venue = ?1 AND ambiente = ?2 AND conta = ?3 AND mercado = ?4 AND simbolo = ?5
               AND tipo_id_externo = ?6 AND id_externo = ?7",
            params![
                f.venue,
                amb,
                f.conta,
                merc,
                simbolo,
                TIPO_CLIENT_ORDER_ID,
                f.client_order_id.como_str()
            ],
            |r| r.get(0),
        )
        .optional()?;
    if entrada != Some(false) {
        return Ok(());
    }
    // A saída fecha posições abertas pelo lado contrário: venda fecha compra, compra fecha venda.
    let lado_da_entrada = match f.lado {
        LadoOrdem::Compra => LadoOrdem::Venda,
        LadoOrdem::Venda => LadoOrdem::Compra,
    };
    devolver_quantidade(
        conn,
        &f.venue,
        amb,
        &f.conta,
        merc,
        &simbolo,
        lado_da_entrada,
        f.qtd,
        agora,
    )?;
    Ok(())
}

/// Devolve ao orçamento o convertido das entradas do lado dado (mesmo símbolo, venue, ambiente,
/// conta e mercado), na proporção de `qtd_fechada`, das mais antigas para as mais novas
/// (SPEC-002 P7). Devolve o total que voltou. Usado pelas saídas do robô e pela liberação de
/// venda manual (R7b.D2).
#[allow(clippy::too_many_arguments)]
fn devolver_quantidade(
    conn: &Connection,
    venue: &str,
    amb: &str,
    conta: &str,
    merc: &str,
    simbolo: &str,
    lado_da_entrada: LadoOrdem,
    qtd_fechada: Decimal,
    agora: &str,
) -> Res<Decimal> {
    let mut st = conn.prepare(
        "SELECT r.id, r.valor, r.convertido, r.devolvido, i.qtd
         FROM reservas r JOIN intencoes i ON i.id = r.intencao_id
         WHERE i.venue = ?1 AND i.ambiente = ?2 AND i.conta = ?3 AND i.mercado = ?4
           AND i.simbolo = ?5 AND i.entrada = 1 AND i.lado = ?6
           AND r.estado IN ('ATIVA', 'CONVERTIDA')
         ORDER BY r.id",
    )?;
    let linhas = st.query_map(
        params![
            venue,
            amb,
            conta,
            merc,
            simbolo,
            texto::lado(lado_da_entrada)
        ],
        |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        },
    )?;
    let mut abertas = Vec::new();
    for l in linhas {
        let (id, valor, convertido, devolvido, qtd) = l?;
        abertas.push((
            id,
            texto::ler_decimal(&valor)?,
            texto::ler_decimal(&convertido)?,
            texto::ler_decimal(&devolvido)?,
            texto::ler_decimal(&qtd)?,
        ));
    }
    let mut a_fechar = qtd_fechada;
    let mut total = Decimal::ZERO;
    for (id, valor, convertido, devolvido, qtd) in abertas {
        if a_fechar <= Decimal::ZERO {
            break;
        }
        let aberto = convertido - devolvido;
        if aberto <= Decimal::ZERO || valor <= Decimal::ZERO || qtd <= Decimal::ZERO {
            continue;
        }
        // quantidade ainda aberta desta entrada: aberto / (valor / qtd)
        let unidades = aberto
            .checked_mul(qtd)
            .and_then(|x| x.checked_div(valor))
            .ok_or_else(estouro)?;
        let (volta, fechadas) = if a_fechar >= unidades {
            (aberto, unidades)
        } else {
            let v = valor
                .checked_mul(a_fechar)
                .and_then(|x| x.checked_div(qtd))
                .ok_or_else(estouro)?;
            (v.min(aberto), a_fechar)
        };
        conn.execute(
            "UPDATE reservas SET devolvido = ?1, atualizada_em = ?2 WHERE id = ?3",
            params![(devolvido + volta).to_string(), agora, id],
        )?;
        a_fechar -= fechadas;
        total += volta;
    }
    Ok(total)
}

/// No desfecho da intenção: `PREENCHIDA` converte o restante; `REJEITADA`, `CANCELADA` e
/// `EXPIRADA` liberam o que não foi convertido. Roda na transação da mudança de estado.
fn encerrar_reserva(
    conn: &Connection,
    intencao_id: i64,
    para: EstadoOrdem,
    em: DateTime<Utc>,
) -> Res<()> {
    let r: Option<(i64, String, String, String)> = conn
        .query_row(
            "SELECT id, valor, liberado, convertido FROM reservas
             WHERE intencao_id = ?1 AND estado = 'ATIVA'",
            [intencao_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((id, valor, liberado, convertido)) = r else {
        return Ok(());
    };
    let (valor, liberado, convertido) = (
        texto::ler_decimal(&valor)?,
        texto::ler_decimal(&liberado)?,
        texto::ler_decimal(&convertido)?,
    );
    let (liberado, convertido) = match para {
        EstadoOrdem::Preenchida => (liberado, valor - liberado),
        EstadoOrdem::Rejeitada | EstadoOrdem::Cancelada | EstadoOrdem::Expirada => {
            (valor - convertido, convertido)
        }
        _ => return Ok(()),
    };
    let estado = if convertido > Decimal::ZERO {
        "CONVERTIDA"
    } else {
        "LIBERADA"
    };
    conn.execute(
        "UPDATE reservas SET liberado = ?1, convertido = ?2, estado = ?3, atualizada_em = ?4
         WHERE id = ?5",
        params![
            liberado.to_string(),
            convertido.to_string(),
            estado,
            texto::instante(em),
            id
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod testes;
