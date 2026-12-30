//! Corretora falsa, em memória e sem rede, programável por chamada.
//!
//! Cada `criar_ordem` consome o próximo [`Comportamento`] da fila (vazia = [`Comportamento::Aceitar`]);
//! cada `cancelar_ordem` consome o próximo [`Cancelamento`]. Todas as chamadas são contadas por
//! [`Metodo`], inclusive as que falham. Como na Binance, um `client_order_id` já usado é recusado
//! (código -2010), o que torna visível no teste qualquer reenvio.
//!
//! **Futuros (R8.D2).** Uma posição líquida por símbolo (modo de posição única), somando os
//! fills de futuros do robô e os manuais, com preço médio e PnL realizado em cada fill que
//! reduz. Regras da falsa, que o adaptador real (R8.D4) precisa conferir com a corretora:
//! - ordem `reduceOnly` (a mercado ou STOP_MARKET) que não reduz a posição atual, ou que é
//!   maior que ela, é recusada na criação (-2022);
//! - STOP_MARKET de futuros fica `ABERTA` e dispara pelo **preço de marcação**
//!   ([`ExchangeFalsa::definir_preco_marcacao`]): venda quando a marcação ≤ disparo, compra
//!   quando ≥. Executa ao último preço (ou à marcação, sem último preço), cortado ao que ainda
//!   reduz a posição; sem nada a reduzir, expira sem fill;
//! - funding ([`ExchangeFalsa::cobrar_funding`]) = −posição × marcação × taxa: com taxa
//!   positiva, comprado paga e vendido recebe.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{
    Ambiente, Candle, ClientOrderId, DateTime, Decimal, Funding, LadoOrdem, Mercado, Simbolo,
    TipoOrdem, Utc,
};

use crate::Exchange;
use crate::tipos::{
    Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, Fill, OrdemAbertaConta, OrdemRemota,
    PedidoOrdem, PosicaoCorretora, PreparoFuturos, RegrasSimbolo, RespostaCancelamento,
    RespostaOrdem, Saldo,
};

/// Códigos e mensagens no estilo da Binance, para os testes do motor lerem algo realista.
const COD_FILTRO: i64 = -1013;
const COD_DUPLICADA: i64 = -2010;
const COD_DESCONHECIDA: i64 = -2011;
const COD_SIMBOLO: i64 = -1121;
const COD_REDUCE_ONLY: i64 = -2022;

/// Resultado programado para a próxima `criar_ordem`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comportamento {
    /// Aceita. Ordem a mercado é preenchida inteira ao preço do símbolo; stop fica `ABERTA`.
    Aceitar,
    /// Aceita e preenche como em `Aceitar`, mas a resposta se perde: devolve
    /// `ResultadoDesconhecido`. A ordem e os fills existem e aparecem nas consultas.
    AceitarETimeout,
    /// Aceita com execução parcial de `qtd` (menor que a do pedido); a ordem fica `PARCIAL`.
    AceitarParcial { qtd: Decimal },
    /// Como `AceitarParcial`, mas a resposta se perde (`ResultadoDesconhecido`).
    AceitarParcialETimeout { qtd: Decimal },
    /// Aceita e responde a ordem já `EXPIRED`, sem execução (ex.: mercado sem liquidez).
    AceitarExpirada,
    /// Recusa por filtro (código -1013); nada é registrado.
    RejeitarPorFiltro,
    /// A requisição não chega à corretora e o cliente vê timeout: nada é registrado.
    Timeout,
    /// 429: nada é registrado.
    LimiteTaxa { tentar_apos: Duration },
}

/// Resultado programado para o próximo `cancelar_ordem`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cancelamento {
    /// Cancela se a ordem estiver viva; senão recusa com -2011.
    Normal,
    /// Cancela, mas a resposta se perde (`ResultadoDesconhecido`).
    CancelarETimeout,
    /// Não chega à corretora (`ResultadoDesconhecido`); a ordem continua como estava.
    Timeout,
    /// 429: nada muda na corretora.
    LimiteTaxa { tentar_apos: Duration },
}

/// Métodos contados.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Metodo {
    CriarOrdem,
    ConsultarOrdem,
    OrdensAbertas,
    Negocios,
    Saldos,
    CancelarOrdem,
    Candles,
    RegrasSimbolo,
    Preco,
    PrecoMarcacao,
    PosicaoFuturos,
    Fundings,
    PrepararFuturos,
}

#[derive(Debug, Default)]
struct Estado {
    agora: Option<DateTime<Utc>>,
    venue: String,
    ambiente: Ambiente,
    conta: String,
    taxa: Decimal,
    /// Ativo da comissão; `None` = cotação do símbolo.
    ativo_taxa: Option<String>,
    negocios_falhando: u32,
    negocios_limitados: u32,
    fila_criar: VecDeque<Comportamento>,
    fila_cancelar: VecDeque<Cancelamento>,
    consultas_falhando: u32,
    precos_falhando: u32,
    saldos_falhando: u32,
    consultas_limitadas: u32,
    consultas_ocultas: u32,
    abertas_falhando: u32,
    abertas_limitadas: u32,
    /// Ordens abertas fora do robô (no site ou no app), vivas até `fechar_ordem_manual`.
    ordens_manuais: Vec<OrdemAbertaConta>,
    precos: HashMap<Simbolo, Decimal>,
    regras: HashMap<Simbolo, RegrasSimbolo>,
    saldos: Vec<Saldo>,
    candles: Vec<(Simbolo, Timeframe, Vec<Candle>)>,
    /// Ordens na ordem de criação.
    ordens: Vec<OrdemRemota>,
    /// Fills na ordem em que aconteceram.
    fills: Vec<Fill>,
    chamadas: HashMap<Metodo, usize>,
    seq_ordem: u64,
    seq_fill: u64,
    /// Futuros: posição líquida (positiva = comprada) e preço médio, por símbolo.
    posicoes: HashMap<Simbolo, (Decimal, Decimal)>,
    marcacao: HashMap<Simbolo, Decimal>,
    marcacao_falhando: u32,
    posicoes_falhando: u32,
    fundings_falhando: u32,
    fundings: Vec<Funding>,
    seq_funding: u64,
    /// Teto de alavancagem por símbolo (a corretora devolve no máximo isto) e símbolos em que a
    /// margem isolada não pega; por padrão, aceita o pedido como veio.
    teto_alavancagem: HashMap<Simbolo, u32>,
    sem_isolada: Vec<Simbolo>,
    preparos_falhando: u32,
}

impl Estado {
    fn contar(&mut self, m: Metodo) {
        *self.chamadas.entry(m).or_insert(0) += 1;
    }

    fn rejeitada(codigo: i64, motivo: &str) -> ErroEnvio {
        ErroEnvio::Rejeitada {
            codigo,
            motivo: motivo.to_owned(),
        }
    }

    fn indice_ordem(&self, simbolo: &Simbolo, id: &ClientOrderId) -> Option<usize> {
        self.ordens
            .iter()
            .position(|o| &o.simbolo == simbolo && &o.client_order_id == id)
    }

    /// Executa `qtd` da ordem `i` ao preço do símbolo e devolve o fill criado.
    fn executar(&mut self, i: usize, qtd: Decimal) -> Result<Fill, ErroEnvio> {
        let simbolo = self.ordens[i].simbolo.clone();
        let preco = *self
            .precos
            .get(&simbolo)
            .ok_or_else(|| Self::rejeitada(COD_SIMBOLO, "Invalid symbol."))?;
        self.executar_a(i, qtd, preco)
    }

    /// Executa `qtd` da ordem `i` a `preco`.
    fn executar_a(&mut self, i: usize, qtd: Decimal, preco: Decimal) -> Result<Fill, ErroEnvio> {
        let pnl_realizado = if self.ordens[i].mercado == Mercado::Futuros {
            let (simbolo, lado) = (self.ordens[i].simbolo.clone(), self.ordens[i].lado);
            self.mover_posicao(&simbolo, lado, qtd, preco)
        } else {
            Decimal::ZERO
        };
        self.seq_fill += 1;
        let o = &mut self.ordens[i];
        o.qtd_executada += qtd;
        o.estado = if o.qtd_executada >= o.qtd {
            EstadoRemoto::Preenchida
        } else {
            EstadoRemoto::Parcial
        };
        let fill = Fill {
            venue: self.venue.clone(),
            ambiente: self.ambiente,
            conta: self.conta.clone(),
            mercado: o.mercado,
            simbolo: o.simbolo.clone(),
            id_ordem: o.id_externo.clone(),
            client_order_id: o.client_order_id.clone(),
            id_negocio: format!("f-{}", self.seq_fill),
            lado: o.lado,
            qtd,
            preco,
            comissao: qtd * preco * self.taxa,
            ativo_comissao: self
                .ativo_taxa
                .clone()
                .unwrap_or_else(|| o.simbolo.cotacao().to_owned()),
            pnl_realizado,
            em: self.agora.unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        };
        self.fills.push(fill.clone());
        Ok(fill)
    }

    fn registrar(
        &mut self,
        p: &PedidoOrdem,
        executar: Option<Decimal>,
    ) -> Result<RespostaOrdem, ErroEnvio> {
        if self
            .ordens
            .iter()
            .any(|o| o.client_order_id == p.client_order_id)
        {
            return Err(Self::rejeitada(COD_DUPLICADA, "Duplicate order sent."));
        }
        if !self.precos.contains_key(&p.simbolo) {
            return Err(Self::rejeitada(COD_SIMBOLO, "Invalid symbol."));
        }
        if p.qtd <= Decimal::ZERO {
            return Err(Self::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"));
        }
        if let Some(r) = self.regras.get(&p.simbolo)
            && (p.qtd < r.qtd_minima || p.qtd > r.qtd_maxima)
        {
            return Err(Self::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"));
        }
        if p.mercado == Mercado::Futuros
            && p.reduzir_apenas
            && p.qtd > self.reduzivel(&p.simbolo, p.lado)
        {
            return Err(Self::rejeitada(
                COD_REDUCE_ONLY,
                "ReduceOnly Order is rejected.",
            ));
        }
        self.seq_ordem += 1;
        self.ordens.push(OrdemRemota {
            client_order_id: p.client_order_id.clone(),
            id_externo: format!("o-{}", self.seq_ordem),
            mercado: p.mercado,
            simbolo: p.simbolo.clone(),
            lado: p.lado,
            tipo: p.tipo,
            qtd: p.qtd,
            qtd_executada: Decimal::ZERO,
            estado: EstadoRemoto::Aberta,
        });
        let i = self.ordens.len() - 1;
        let mut fills = Vec::new();
        if let Some(qtd) = executar {
            fills.push(self.executar(i, qtd)?);
        }
        Ok(RespostaOrdem {
            ordem: self.ordens[i].clone(),
            fills,
        })
    }
}

impl Estado {
    /// Quanto uma ordem de `lado` ainda reduz da posição de futuros do símbolo.
    fn reduzivel(&self, simbolo: &Simbolo, lado: LadoOrdem) -> Decimal {
        let (qtd, _) = self
            .posicoes
            .get(simbolo)
            .copied()
            .unwrap_or((Decimal::ZERO, Decimal::ZERO));
        match lado {
            LadoOrdem::Venda if qtd > Decimal::ZERO => qtd,
            LadoOrdem::Compra if qtd < Decimal::ZERO => -qtd,
            _ => Decimal::ZERO,
        }
    }

    /// Aplica um fill de futuros à posição do símbolo e devolve o PnL realizado: o que reduz
    /// realiza `(preço − médio) × reduzido × sinal da posição`; o que aumenta muda o médio; o
    /// que passa do zero abre o outro lado ao preço do fill.
    fn mover_posicao(
        &mut self,
        simbolo: &Simbolo,
        lado: LadoOrdem,
        qtd: Decimal,
        preco: Decimal,
    ) -> Decimal {
        let (atual, medio) = self
            .posicoes
            .get(simbolo)
            .copied()
            .unwrap_or((Decimal::ZERO, Decimal::ZERO));
        let movimento = match lado {
            LadoOrdem::Compra => qtd,
            LadoOrdem::Venda => -qtd,
        };
        let nova = atual + movimento;
        let mesmo_lado = atual.is_zero() || (atual > Decimal::ZERO) == (movimento > Decimal::ZERO);
        let (pnl, novo_medio) = if mesmo_lado {
            let medio = (atual.abs() * medio + qtd * preco) / (atual.abs() + qtd);
            (Decimal::ZERO, medio)
        } else {
            let reduzido = qtd.min(atual.abs());
            let sinal = if atual > Decimal::ZERO {
                Decimal::ONE
            } else {
                -Decimal::ONE
            };
            let pnl = (preco - medio) * reduzido * sinal;
            let medio = if nova.is_zero() {
                Decimal::ZERO
            } else if (nova > Decimal::ZERO) == (atual > Decimal::ZERO) {
                medio
            } else {
                preco
            };
            (pnl, medio)
        };
        self.posicoes.insert(simbolo.clone(), (nova, novo_medio));
        pnl
    }

    /// Dispara os STOP_MARKET de futuros vivos do símbolo que a marcação alcançou.
    fn disparar_stops(&mut self, simbolo: &Simbolo, marcacao: Decimal) -> Vec<Fill> {
        let mut fills = Vec::new();
        for i in 0..self.ordens.len() {
            let o = &self.ordens[i];
            let TipoOrdem::StopMercado { disparo } = o.tipo else {
                continue;
            };
            if &o.simbolo != simbolo || o.mercado != Mercado::Futuros || !o.estado.viva() {
                continue;
            }
            let alcancou = match o.lado {
                LadoOrdem::Venda => marcacao <= disparo,
                LadoOrdem::Compra => marcacao >= disparo,
            };
            if !alcancou {
                continue;
            }
            let resto = o.qtd - o.qtd_executada;
            let qtd = resto.min(self.reduzivel(simbolo, o.lado));
            if qtd <= Decimal::ZERO {
                self.ordens[i].estado = EstadoRemoto::Expirada;
                continue;
            }
            let preco = self.precos.get(simbolo).copied().unwrap_or(marcacao);
            if let Ok(f) = self.executar_a(i, qtd, preco) {
                // Cortado ao que reduzia: o resto não executa mais.
                if self.ordens[i].qtd_executada < self.ordens[i].qtd {
                    self.ordens[i].estado = EstadoRemoto::Expirada;
                }
                fills.push(f);
            }
        }
        fills
    }
}

/// Corretora falsa. Ver o módulo para as regras.
#[derive(Debug)]
pub struct ExchangeFalsa {
    estado: Mutex<Estado>,
}

impl Default for ExchangeFalsa {
    fn default() -> Self {
        Self::nova()
    }
}

impl ExchangeFalsa {
    /// Corretora vazia: venue `falsa`, ambiente demo, conta `teste`, taxa zero, relógio em 1970-01-01.
    pub fn nova() -> Self {
        ExchangeFalsa {
            estado: Mutex::new(Estado {
                venue: "falsa".to_owned(),
                conta: "teste".to_owned(),
                ..Estado::default()
            }),
        }
    }

    /// Trava o estado. Um teste que entrou em pânico com a trava não invalida a falsa.
    fn estado(&self) -> MutexGuard<'_, Estado> {
        self.estado.lock().unwrap_or_else(|e| e.into_inner())
    }

    // --- programação -----------------------------------------------------------------------

    /// Enfileira o resultado de uma próxima `criar_ordem`.
    pub fn programar(&self, c: Comportamento) -> &Self {
        self.estado().fila_criar.push_back(c);
        self
    }

    /// Enfileira o resultado de um próximo `cancelar_ordem`.
    pub fn programar_cancelamento(&self, c: Cancelamento) -> &Self {
        self.estado().fila_cancelar.push_back(c);
        self
    }

    /// As próximas `n` consultas de ordem (`consultar_ordem_por_client_id` e `ordens_abertas`)
    /// falham com `Indisponivel`.
    pub fn falhar_consultas(&self, n: u32) -> &Self {
        self.estado().consultas_falhando = n;
        self
    }

    /// As próximas `n` chamadas de `saldos` falham com `Indisponivel`.
    pub fn falhar_saldos(&self, n: u32) -> &Self {
        self.estado().saldos_falhando = n;
        self
    }

    /// As próximas `n` chamadas de `preco` falham com `Indisponivel`.
    pub fn falhar_precos(&self, n: u32) -> &Self {
        self.estado().precos_falhando = n;
        self
    }

    /// As próximas `n` chamadas de `consultar_ordem_por_client_id` devolvem `LimiteTaxa`
    /// (60 s).
    pub fn limitar_consultas(&self, n: u32) -> &Self {
        self.estado().consultas_limitadas = n;
        self
    }

    /// As próximas `n` chamadas de `ordens_abertas_da_conta` falham com `Indisponivel`.
    pub fn falhar_ordens_abertas(&self, n: u32) -> &Self {
        self.estado().abertas_falhando = n;
        self
    }

    /// As próximas `n` chamadas de `ordens_abertas_da_conta` devolvem `LimiteTaxa` (60 s).
    pub fn limitar_ordens_abertas(&self, n: u32) -> &Self {
        self.estado().abertas_limitadas = n;
        self
    }

    /// As próximas `n` chamadas de `negocios` devolvem `LimiteTaxa` (60 s).
    pub fn limitar_negocios(&self, n: u32) -> &Self {
        self.estado().negocios_limitados = n;
        self
    }

    /// As próximas `n` chamadas de `consultar_ordem_por_client_id` respondem `None` mesmo que a
    /// ordem exista (atraso de visibilidade da corretora).
    pub fn ocultar_consultas(&self, n: u32) -> &Self {
        self.estado().consultas_ocultas = n;
        self
    }

    /// Preço de execução das ordens a mercado do símbolo. Símbolo sem preço é recusado (-1121).
    pub fn definir_preco(&self, simbolo: &Simbolo, preco: Decimal) -> &Self {
        self.estado().precos.insert(simbolo.clone(), preco);
        self
    }

    pub fn definir_regras(&self, regras: RegrasSimbolo) -> &Self {
        self.estado().regras.insert(regras.simbolo.clone(), regras);
        self
    }

    pub fn definir_saldo(&self, ativo: &str, livre: Decimal, bloqueado: Decimal) -> &Self {
        let mut e = self.estado();
        e.saldos.retain(|s| s.ativo != ativo);
        e.saldos.push(Saldo {
            ativo: ativo.to_owned(),
            livre,
            bloqueado,
        });
        self
    }

    pub fn definir_candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        candles: Vec<Candle>,
    ) -> &Self {
        let mut e = self.estado();
        e.candles
            .retain(|(s, t, _)| !(s == simbolo && *t == timeframe));
        e.candles.push((simbolo.clone(), timeframe, candles));
        self
    }

    /// Ativo em que a comissão é cobrada (ex.: BNB ou o próprio ativo base). O valor continua
    /// `qtd × preço × taxa`; só o ativo muda.
    pub fn definir_ativo_taxa(&self, ativo: &str) -> &Self {
        self.estado().ativo_taxa = Some(ativo.to_owned());
        self
    }

    /// As próximas `n` chamadas de `negocios` falham com `Indisponivel`.
    pub fn falhar_negocios(&self, n: u32) -> &Self {
        self.estado().negocios_falhando = n;
        self
    }

    /// Comissão por fill = qtd × preço × taxa, no ativo de cotação (ou no de
    /// [`ExchangeFalsa::definir_ativo_taxa`]).
    pub fn definir_taxa(&self, taxa: Decimal) -> &Self {
        self.estado().taxa = taxa;
        self
    }

    pub fn definir_agora(&self, agora: DateTime<Utc>) -> &Self {
        self.estado().agora = Some(agora);
        self
    }

    /// Ambiente gravado nos fills (padrão: demo).
    pub fn definir_ambiente(&self, ambiente: Ambiente) -> &Self {
        self.estado().ambiente = ambiente;
        self
    }

    pub fn definir_conta(&self, venue: &str, conta: &str) -> &Self {
        let mut e = self.estado();
        e.venue = venue.to_owned();
        e.conta = conta.to_owned();
        self
    }

    // --- eventos da corretora --------------------------------------------------------------

    /// Executa mais `qtd` de uma ordem viva (fill que chega depois da resposta).
    pub fn preencher(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
        qtd: Decimal,
    ) -> Result<Fill, ErroEnvio> {
        let mut e = self.estado();
        let i = e
            .indice_ordem(simbolo, client_order_id)
            .filter(|&i| e.ordens[i].estado.viva())
            .ok_or_else(|| Estado::rejeitada(COD_DESCONHECIDA, "Unknown order sent."))?;
        let resto = e.ordens[i].qtd - e.ordens[i].qtd_executada;
        if qtd <= Decimal::ZERO || qtd > resto {
            return Err(Estado::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"));
        }
        e.executar(i, qtd)
    }

    /// Muda o estado que a corretora mostra para a ordem (ex.: expirada ou cancelada fora do
    /// robô). Só para testes de reconciliação; não cria fill.
    pub fn forcar_estado(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
        estado: EstadoRemoto,
    ) -> Result<(), ErroEnvio> {
        let mut e = self.estado();
        let i = e
            .indice_ordem(simbolo, client_order_id)
            .ok_or_else(|| Estado::rejeitada(COD_DESCONHECIDA, "Unknown order sent."))?;
        e.ordens[i].estado = estado;
        Ok(())
    }

    /// Negócio feito fora do robô (no site ou no app): sem ordem do robô, com client id
    /// `web_manual<n>`, ao preço definido para o símbolo, sem comissão. Aparece nos negócios do
    /// símbolo como qualquer outro.
    pub fn negocio_manual(
        &self,
        simbolo: &Simbolo,
        lado: LadoOrdem,
        qtd: Decimal,
    ) -> Result<Fill, ErroEnvio> {
        self.negocio_manual_no_mercado(simbolo, lado, qtd, Mercado::Spot)
    }

    /// Como [`ExchangeFalsa::negocio_manual`], no mercado dado (o fill de um mercado que não é
    /// o da conta lida não deve entrar).
    pub fn negocio_manual_no_mercado(
        &self,
        simbolo: &Simbolo,
        lado: LadoOrdem,
        qtd: Decimal,
        mercado: Mercado,
    ) -> Result<Fill, ErroEnvio> {
        let mut e = self.estado();
        let preco = *e
            .precos
            .get(simbolo)
            .ok_or_else(|| Estado::rejeitada(COD_SIMBOLO, "Invalid symbol."))?;
        let pnl_realizado = if mercado == Mercado::Futuros {
            e.mover_posicao(simbolo, lado, qtd, preco)
        } else {
            Decimal::ZERO
        };
        e.seq_fill += 1;
        let n = e.seq_fill;
        let fill = Fill {
            venue: e.venue.clone(),
            ambiente: e.ambiente,
            conta: e.conta.clone(),
            mercado,
            simbolo: simbolo.clone(),
            id_ordem: format!("manual-{n}"),
            client_order_id: ClientOrderId::novo(format!("web_manual{n}"))
                .map_err(|_| Estado::rejeitada(COD_FILTRO, "client id"))?,
            id_negocio: format!("f-{n}"),
            lado,
            qtd,
            preco,
            comissao: Decimal::ZERO,
            ativo_comissao: simbolo.cotacao().to_owned(),
            pnl_realizado,
            em: e.agora.unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        };
        e.fills.push(fill.clone());
        Ok(fill)
    }

    /// Ordem aberta fora do robô (no site ou no app), com client id `web_aberta<n>`. Aparece só
    /// em `ordens_abertas_da_conta`, como uma `LIMIT` que o robô não entende, e não executa.
    pub fn ordem_manual_aberta(
        &self,
        simbolo: &Simbolo,
        lado: LadoOrdem,
        tipo: &str,
        qtd: Decimal,
        preco: Option<Decimal>,
    ) -> OrdemAbertaConta {
        let mut e = self.estado();
        e.seq_ordem += 1;
        let o = OrdemAbertaConta {
            client_order_id: format!("web_aberta{}", e.seq_ordem),
            id_externo: format!("o-{}", e.seq_ordem),
            simbolo: simbolo.clone(),
            lado,
            tipo: tipo.to_owned(),
            qtd,
            qtd_executada: Decimal::ZERO,
            preco,
        };
        e.ordens_manuais.push(o.clone());
        o
    }

    /// Posição de futuros que a conta já tem no símbolo (aberta antes, sem fill na falsa):
    /// `qtd` positiva = comprada, negativa = vendida, ao preço médio `entrada`.
    pub fn definir_posicao_futuros(
        &self,
        simbolo: &Simbolo,
        qtd: Decimal,
        entrada: Decimal,
    ) -> &Self {
        self.estado()
            .posicoes
            .insert(simbolo.clone(), (qtd, entrada));
        self
    }

    /// Muda o preço de marcação do símbolo e dispara os STOP_MARKET de futuros que ele alcança
    /// (ver o módulo). Devolve os fills dos stops disparados.
    pub fn definir_preco_marcacao(&self, simbolo: &Simbolo, preco: Decimal) -> Vec<Fill> {
        let mut e = self.estado();
        e.marcacao.insert(simbolo.clone(), preco);
        e.disparar_stops(simbolo, preco)
    }

    /// As próximas `n` consultas do preço de marcação falham.
    pub fn falhar_precos_marcacao(&self, n: u32) -> &Self {
        self.estado().marcacao_falhando = n;
        self
    }

    /// As próximas `n` consultas da posição de futuros falham.
    pub fn falhar_posicoes(&self, n: u32) -> &Self {
        self.estado().posicoes_falhando = n;
        self
    }

    /// A corretora limita a alavancagem do símbolo a `teto` (devolve o menor dos dois).
    pub fn limitar_alavancagem(&self, simbolo: &Simbolo, teto: u32) -> &Self {
        self.estado().teto_alavancagem.insert(simbolo.clone(), teto);
        self
    }

    /// A margem do símbolo fica cruzada, mesmo pedindo isolada.
    pub fn recusar_isolada(&self, simbolo: &Simbolo) -> &Self {
        self.estado().sem_isolada.push(simbolo.clone());
        self
    }

    /// As próximas `n` preparações falham.
    pub fn falhar_preparos(&self, n: u32) -> &Self {
        self.estado().preparos_falhando = n;
        self
    }

    /// As próximas `n` consultas de funding falham.
    pub fn falhar_fundings(&self, n: u32) -> &Self {
        self.estado().fundings_falhando = n;
        self
    }

    /// Cobra (ou paga) o funding do símbolo no instante do relógio da falsa, sobre a posição de
    /// futuros e a marcação: valor = −posição × marcação × taxa, na cotação. Sem posição ou sem
    /// marcação, nada.
    pub fn cobrar_funding(&self, simbolo: &Simbolo, taxa: Decimal) -> Option<Funding> {
        let mut e = self.estado();
        let (qtd, _) = e.posicoes.get(simbolo).copied()?;
        let marcacao = e.marcacao.get(simbolo).copied()?;
        if qtd.is_zero() {
            return None;
        }
        e.seq_funding += 1;
        let f = Funding {
            venue: e.venue.clone(),
            ambiente: e.ambiente,
            conta: e.conta.clone(),
            simbolo: simbolo.clone(),
            id_externo: format!("fund-{}", e.seq_funding),
            valor: -(qtd * marcacao * taxa),
            ativo: simbolo.cotacao().to_owned(),
            em: e.agora.unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
        };
        e.fundings.push(f.clone());
        Some(f)
    }

    /// A ordem manual aberta deixa de existir (cancelada ou executada no site).
    pub fn fechar_ordem_manual(&self, client_order_id: &str) -> &Self {
        self.estado()
            .ordens_manuais
            .retain(|o| o.client_order_id != client_order_id);
        self
    }

    // --- inspeção --------------------------------------------------------------------------

    /// Chamadas feitas ao método, com sucesso ou erro.
    pub fn chamadas(&self, m: Metodo) -> usize {
        self.estado().chamadas.get(&m).copied().unwrap_or(0)
    }

    /// Todas as ordens que a corretora aceitou, na ordem de criação.
    pub fn ordens(&self) -> Vec<OrdemRemota> {
        self.estado().ordens.clone()
    }

    /// Todos os fills, na ordem em que aconteceram.
    pub fn fills(&self) -> Vec<Fill> {
        self.estado().fills.clone()
    }

    /// Comportamentos de criação ainda não consumidos.
    pub fn pendentes(&self) -> usize {
        self.estado().fila_criar.len()
    }
}

impl Exchange for ExchangeFalsa {
    fn criar_ordem(&self, p: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        let mut e = self.estado();
        e.contar(Metodo::CriarOrdem);
        let mercado_inteiro = match p.tipo {
            TipoOrdem::Mercado => Some(p.qtd),
            TipoOrdem::StopMercado { .. } => None,
        };
        match e.fila_criar.pop_front().unwrap_or(Comportamento::Aceitar) {
            Comportamento::Aceitar => e.registrar(p, mercado_inteiro),
            Comportamento::AceitarETimeout => {
                // O resultado da corretora fica registrado; o cliente só vê o timeout.
                let _ = e.registrar(p, mercado_inteiro);
                Err(ErroEnvio::ResultadoDesconhecido(
                    "timeout lendo a resposta".to_owned(),
                ))
            }
            Comportamento::AceitarExpirada => {
                let mut r = e.registrar(p, None)?;
                if let Some(o) = e.ordens.last_mut() {
                    o.estado = EstadoRemoto::Expirada;
                }
                r.ordem.estado = EstadoRemoto::Expirada;
                Ok(r)
            }
            Comportamento::AceitarParcial { qtd } => {
                if qtd <= Decimal::ZERO || qtd >= p.qtd {
                    return Err(Estado::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"));
                }
                e.registrar(p, Some(qtd))
            }
            Comportamento::AceitarParcialETimeout { qtd } => {
                if qtd <= Decimal::ZERO || qtd >= p.qtd {
                    return Err(Estado::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"));
                }
                let _ = e.registrar(p, Some(qtd));
                Err(ErroEnvio::ResultadoDesconhecido(
                    "timeout lendo a resposta".to_owned(),
                ))
            }
            Comportamento::RejeitarPorFiltro => {
                Err(Estado::rejeitada(COD_FILTRO, "Filter failure: LOT_SIZE"))
            }
            Comportamento::Timeout => Err(ErroEnvio::ResultadoDesconhecido(
                "timeout ao conectar".to_owned(),
            )),
            Comportamento::LimiteTaxa { tentar_apos } => Err(ErroEnvio::LimiteTaxa { tentar_apos }),
        }
    }

    fn consultar_ordem_por_client_id(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::ConsultarOrdem);
        if e.consultas_limitadas > 0 {
            e.consultas_limitadas -= 1;
            return Err(ErroConsulta::LimiteTaxa {
                tentar_apos: Duration::from_secs(60),
            });
        }
        if e.consultas_falhando > 0 {
            e.consultas_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("timeout na consulta".to_owned()));
        }
        if e.consultas_ocultas > 0 {
            e.consultas_ocultas -= 1;
            return Ok(None);
        }
        Ok(e.indice_ordem(simbolo, client_order_id)
            .map(|i| e.ordens[i].clone()))
    }

    fn ordens_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::OrdensAbertas);
        if e.consultas_falhando > 0 {
            e.consultas_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("timeout na consulta".to_owned()));
        }
        Ok(e.ordens
            .iter()
            .filter(|o| &o.simbolo == simbolo && o.estado.viva())
            .cloned()
            .collect())
    }

    fn ordens_abertas_da_conta(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemAbertaConta>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::OrdensAbertas);
        if e.abertas_limitadas > 0 {
            e.abertas_limitadas -= 1;
            return Err(ErroConsulta::LimiteTaxa {
                tentar_apos: Duration::from_secs(60),
            });
        }
        if e.abertas_falhando > 0 {
            e.abertas_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("timeout na consulta".to_owned()));
        }
        let do_robo = e
            .ordens
            .iter()
            .filter(|o| &o.simbolo == simbolo && o.estado.viva())
            .cloned()
            .map(OrdemAbertaConta::from);
        let manuais = e
            .ordens_manuais
            .iter()
            .filter(|o| &o.simbolo == simbolo)
            .cloned();
        Ok(do_robo.chain(manuais).collect())
    }

    fn negocios(&self, simbolo: &Simbolo, desde: &Cursor) -> Result<Vec<Fill>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::Negocios);
        if e.negocios_limitados > 0 {
            e.negocios_limitados -= 1;
            return Err(ErroConsulta::LimiteTaxa {
                tentar_apos: Duration::from_secs(60),
            });
        }
        if e.negocios_falhando > 0 {
            e.negocios_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        let inicio = match desde {
            Cursor::Inicio => 0,
            Cursor::AposNegocio(id) => {
                e.fills
                    .iter()
                    .position(|f| &f.id_negocio == id)
                    .ok_or_else(|| ErroConsulta::CursorInvalido(id.clone()))?
                    + 1
            }
        };
        Ok(e.fills[inicio..]
            .iter()
            .filter(|f| &f.simbolo == simbolo)
            .cloned()
            .collect())
    }

    fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::Saldos);
        if e.saldos_falhando > 0 {
            e.saldos_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        Ok(e.saldos.clone())
    }

    fn cancelar_ordem(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio> {
        let mut e = self.estado();
        e.contar(Metodo::CancelarOrdem);
        let modo = e.fila_cancelar.pop_front().unwrap_or(Cancelamento::Normal);
        if modo == Cancelamento::Timeout {
            return Err(ErroEnvio::ResultadoDesconhecido(
                "timeout ao conectar".to_owned(),
            ));
        }
        if let Cancelamento::LimiteTaxa { tentar_apos } = modo {
            return Err(ErroEnvio::LimiteTaxa { tentar_apos });
        }
        let i = e
            .indice_ordem(simbolo, client_order_id)
            .filter(|&i| e.ordens[i].estado.viva())
            .ok_or_else(|| Estado::rejeitada(COD_DESCONHECIDA, "Unknown order sent."))?;
        e.ordens[i].estado = EstadoRemoto::Cancelada;
        if modo == Cancelamento::CancelarETimeout {
            return Err(ErroEnvio::ResultadoDesconhecido(
                "timeout lendo a resposta".to_owned(),
            ));
        }
        Ok(RespostaCancelamento {
            ordem: e.ordens[i].clone(),
        })
    }

    fn candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        limite: usize,
    ) -> Result<Vec<Candle>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::Candles);
        let (_, _, todos) = e
            .candles
            .iter()
            .find(|(s, t, _)| s == simbolo && *t == timeframe)
            .ok_or_else(|| ErroConsulta::SimboloDesconhecido(simbolo.clone()))?;
        let fechados: Vec<Candle> = todos.iter().filter(|c| c.fechado()).cloned().collect();
        let corte = fechados.len().saturating_sub(limite);
        Ok(fechados[corte..].to_vec())
    }

    fn regras_simbolo(&self, simbolo: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::RegrasSimbolo);
        e.regras
            .get(simbolo)
            .cloned()
            .ok_or_else(|| ErroConsulta::SimboloDesconhecido(simbolo.clone()))
    }

    fn preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::Preco);
        if e.precos_falhando > 0 {
            e.precos_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        e.precos
            .get(simbolo)
            .copied()
            .ok_or_else(|| ErroConsulta::SimboloDesconhecido(simbolo.clone()))
    }

    fn preco_marcacao(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::PrecoMarcacao);
        if e.marcacao_falhando > 0 {
            e.marcacao_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        e.marcacao
            .get(simbolo)
            .copied()
            .ok_or_else(|| ErroConsulta::SimboloDesconhecido(simbolo.clone()))
    }

    fn posicao_futuros(&self, simbolo: &Simbolo) -> Result<PosicaoCorretora, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::PosicaoFuturos);
        if e.posicoes_falhando > 0 {
            e.posicoes_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("timeout na consulta".to_owned()));
        }
        let (qtd, entrada) = e
            .posicoes
            .get(simbolo)
            .copied()
            .unwrap_or((Decimal::ZERO, Decimal::ZERO));
        Ok(PosicaoCorretora {
            simbolo: simbolo.clone(),
            qtd,
            entrada,
        })
    }

    fn preparar_futuros(
        &self,
        simbolo: &Simbolo,
        alavancagem: u32,
    ) -> Result<PreparoFuturos, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::PrepararFuturos);
        if e.preparos_falhando > 0 {
            e.preparos_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        let teto = e.teto_alavancagem.get(simbolo).copied().unwrap_or(u32::MAX);
        Ok(PreparoFuturos {
            alavancagem: alavancagem.min(teto),
            margem_isolada: !e.sem_isolada.contains(simbolo),
        })
    }

    fn fundings(
        &self,
        simbolo: &Simbolo,
        desde: DateTime<Utc>,
    ) -> Result<Vec<Funding>, ErroConsulta> {
        let mut e = self.estado();
        e.contar(Metodo::Fundings);
        if e.fundings_falhando > 0 {
            e.fundings_falhando -= 1;
            return Err(ErroConsulta::Indisponivel("falha programada".into()));
        }
        Ok(e.fundings
            .iter()
            .filter(|f| &f.simbolo == simbolo && f.em >= desde)
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use autotrade_dominio::{EstadoOrdem, LadoOrdem, Mercado};

    fn btc() -> Simbolo {
        Simbolo::novo("BTC", "USDT").unwrap()
    }

    fn eth() -> Simbolo {
        Simbolo::novo("ETH", "USDT").unwrap()
    }

    fn cid(s: &str) -> ClientOrderId {
        ClientOrderId::novo(s).unwrap()
    }

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn pedido(id: &str, simbolo: Simbolo, qtd: &str) -> PedidoOrdem {
        PedidoOrdem {
            client_order_id: cid(id),
            mercado: Mercado::Spot,
            simbolo,
            lado: LadoOrdem::Compra,
            tipo: TipoOrdem::Mercado,
            qtd: d(qtd),
            reduzir_apenas: false,
        }
    }

    fn falsa() -> ExchangeFalsa {
        let f = ExchangeFalsa::nova();
        f.definir_preco(&btc(), d("50000"))
            .definir_preco(&eth(), d("3000"));
        f
    }

    #[test]
    fn aceitar_mercado_preenche_inteira() {
        let f = falsa();
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        assert_eq!(r.ordem.estado, EstadoRemoto::Preenchida);
        assert_eq!(r.ordem.qtd_executada, d("0.01"));
        assert_eq!(r.fills.len(), 1);
        assert_eq!(r.fills[0].preco, d("50000"));
        assert_eq!(r.fills[0].qtd, d("0.01"));
        assert_eq!(r.fills[0].venue, "falsa");
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
        assert_eq!(f.fills(), r.fills);
    }

    #[test]
    fn aceitar_e_timeout_registra_a_ordem_mas_devolve_resultado_desconhecido() {
        let f = falsa();
        f.programar(Comportamento::AceitarETimeout);
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        assert!(matches!(r, Err(ErroEnvio::ResultadoDesconhecido(_))));
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
        let o = f
            .consultar_ordem_por_client_id(&btc(), &cid("a1"))
            .unwrap()
            .expect("a ordem foi aceita antes do timeout");
        assert_eq!(o.estado, EstadoRemoto::Preenchida);
        assert_eq!(f.negocios(&btc(), &Cursor::Inicio).unwrap().len(), 1);
    }

    #[test]
    fn timeout_sem_aceite_nao_registra() {
        let f = falsa();
        f.programar(Comportamento::Timeout);
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        assert!(matches!(r, Err(ErroEnvio::ResultadoDesconhecido(_))));
        assert_eq!(
            f.consultar_ordem_por_client_id(&btc(), &cid("a1")).unwrap(),
            None
        );
        assert!(f.ordens().is_empty());
        assert!(f.fills().is_empty());
    }

    #[test]
    fn rejeitar_por_filtro_nao_registra() {
        let f = falsa();
        f.programar(Comportamento::RejeitarPorFiltro);
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        assert!(matches!(
            r,
            Err(ErroEnvio::Rejeitada {
                codigo: COD_FILTRO,
                ..
            })
        ));
        assert!(f.ordens().is_empty());
        assert_eq!(
            f.consultar_ordem_por_client_id(&btc(), &cid("a1")).unwrap(),
            None
        );
    }

    #[test]
    fn limite_de_taxa_nao_registra() {
        let f = falsa();
        f.programar(Comportamento::LimiteTaxa {
            tentar_apos: Duration::from_secs(30),
        });
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        assert_eq!(
            r,
            Err(ErroEnvio::LimiteTaxa {
                tentar_apos: Duration::from_secs(30)
            })
        );
        assert!(f.ordens().is_empty());
    }

    #[test]
    fn fila_e_consumida_em_ordem_e_depois_volta_a_aceitar() {
        let f = falsa();
        f.programar(Comportamento::RejeitarPorFiltro)
            .programar(Comportamento::Timeout);
        assert_eq!(f.pendentes(), 2);
        assert!(matches!(
            f.criar_ordem(&pedido("a1", btc(), "0.01")),
            Err(ErroEnvio::Rejeitada { .. })
        ));
        assert!(matches!(
            f.criar_ordem(&pedido("a2", btc(), "0.01")),
            Err(ErroEnvio::ResultadoDesconhecido(_))
        ));
        assert!(f.criar_ordem(&pedido("a3", btc(), "0.01")).is_ok());
        assert_eq!(f.pendentes(), 0);
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 3);
    }

    #[test]
    fn client_order_id_repetido_e_recusado_e_contado() {
        let f = falsa();
        f.programar(Comportamento::AceitarETimeout);
        let _ = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01"));
        assert!(matches!(
            r,
            Err(ErroEnvio::Rejeitada {
                codigo: COD_DUPLICADA,
                ..
            })
        ));
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
        assert_eq!(f.ordens().len(), 1);
        assert_eq!(f.fills().len(), 1);
    }

    #[test]
    fn parcial_depois_resto_e_parcial_depois_cancelamento() {
        let f = falsa();
        f.programar(Comportamento::AceitarParcial { qtd: d("0.004") })
            .programar(Comportamento::AceitarParcial { qtd: d("0.3") });

        let r = f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        assert_eq!(r.ordem.estado, EstadoRemoto::Parcial);
        assert_eq!(r.ordem.qtd_executada, d("0.004"));
        assert_eq!(f.ordens_abertas(&btc()).unwrap().len(), 1);
        let fill = f.preencher(&btc(), &cid("a1"), d("0.006")).unwrap();
        assert_eq!(fill.qtd, d("0.006"));
        let o = f
            .consultar_ordem_por_client_id(&btc(), &cid("a1"))
            .unwrap()
            .unwrap();
        assert_eq!(o.estado, EstadoRemoto::Preenchida);
        assert!(f.ordens_abertas(&btc()).unwrap().is_empty());

        let r = f.criar_ordem(&pedido("b1", eth(), "1")).unwrap();
        assert_eq!(r.ordem.estado, EstadoRemoto::Parcial);
        let c = f.cancelar_ordem(&eth(), &cid("b1")).unwrap();
        assert_eq!(c.ordem.estado, EstadoRemoto::Cancelada);
        assert_eq!(c.ordem.qtd_executada, d("0.3"));
        assert!(f.ordens_abertas(&eth()).unwrap().is_empty());
        // Não preenche ordem morta nem cancela de novo.
        assert!(f.preencher(&eth(), &cid("b1"), d("0.1")).is_err());
        assert!(matches!(
            f.cancelar_ordem(&eth(), &cid("b1")),
            Err(ErroEnvio::Rejeitada {
                codigo: COD_DESCONHECIDA,
                ..
            })
        ));
    }

    #[test]
    fn parcial_maior_ou_igual_ao_pedido_e_recusado() {
        let f = falsa();
        f.programar(Comportamento::AceitarParcial { qtd: d("0.01") });
        assert!(f.criar_ordem(&pedido("a1", btc(), "0.01")).is_err());
        assert!(f.ordens().is_empty());
        let f = falsa();
        f.programar(Comportamento::Aceitar);
        f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        assert!(f.preencher(&btc(), &cid("a1"), d("0.001")).is_err());
    }

    #[test]
    fn stop_fica_aberta_sem_fill() {
        let f = falsa();
        let mut p = pedido("s1", btc(), "0.01");
        p.lado = LadoOrdem::Venda;
        p.tipo = TipoOrdem::StopMercado {
            disparo: d("48000"),
        };
        let r = f.criar_ordem(&p).unwrap();
        assert_eq!(r.ordem.estado, EstadoRemoto::Aberta);
        assert!(r.fills.is_empty());
        assert_eq!(f.ordens_abertas(&btc()).unwrap().len(), 1);
        assert!(f.ordens_abertas(&eth()).unwrap().is_empty());
    }

    #[test]
    fn regras_e_simbolo_sem_preco_recusam() {
        let f = falsa();
        f.definir_regras(RegrasSimbolo {
            simbolo: btc(),
            qtd_minima: d("0.001"),
            qtd_maxima: d("10"),
            passo_qtd: d("0.001"),
            passo_preco: d("0.01"),
            nocional_minimo: d("5"),
        });
        assert!(matches!(
            f.criar_ordem(&pedido("a1", btc(), "0.0001")),
            Err(ErroEnvio::Rejeitada {
                codigo: COD_FILTRO,
                ..
            })
        ));
        assert!(matches!(
            f.criar_ordem(&pedido("a2", btc(), "11")),
            Err(ErroEnvio::Rejeitada {
                codigo: COD_FILTRO,
                ..
            })
        ));
        assert!(f.criar_ordem(&pedido("a3", btc(), "0.001")).is_ok());
        let sol = Simbolo::novo("SOL", "USDT").unwrap();
        assert!(matches!(
            f.criar_ordem(&pedido("a4", sol, "1")),
            Err(ErroEnvio::Rejeitada {
                codigo: COD_SIMBOLO,
                ..
            })
        ));
        assert_eq!(f.regras_simbolo(&btc()).unwrap().qtd_minima, d("0.001"));
        assert!(f.regras_simbolo(&eth()).is_err());
    }

    #[test]
    fn preco_e_saldos_com_falhas_programadas() {
        let f = ExchangeFalsa::nova();
        assert_eq!(
            f.preco(&btc()).unwrap_err(),
            ErroConsulta::SimboloDesconhecido(btc())
        );
        f.definir_preco(&btc(), d("50000"))
            .definir_saldo("USDT", d("10"), Decimal::ZERO);
        f.falhar_precos(1).falhar_saldos(1);
        assert!(matches!(
            f.preco(&btc()),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert_eq!(f.preco(&btc()).unwrap(), d("50000"));
        assert!(matches!(f.saldos(), Err(ErroConsulta::Indisponivel(_))));
        assert_eq!(f.saldos().unwrap()[0].livre, d("10"));
        assert_eq!(f.chamadas(Metodo::Preco), 3);
        assert_eq!(f.chamadas(Metodo::Saldos), 2);
    }

    #[test]
    fn consultas_falhando_e_ocultas() {
        let f = falsa();
        f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        f.falhar_consultas(2);
        assert!(matches!(
            f.consultar_ordem_por_client_id(&btc(), &cid("a1")),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert!(f.ordens_abertas(&btc()).is_err());
        f.ocultar_consultas(1);
        assert_eq!(
            f.consultar_ordem_por_client_id(&btc(), &cid("a1")).unwrap(),
            None
        );
        assert!(
            f.consultar_ordem_por_client_id(&btc(), &cid("a1"))
                .unwrap()
                .is_some()
        );
        // Consulta no símbolo errado não acha.
        assert_eq!(
            f.consultar_ordem_por_client_id(&eth(), &cid("a1")).unwrap(),
            None
        );
        assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 4);
        assert_eq!(f.chamadas(Metodo::OrdensAbertas), 1);
    }

    #[test]
    fn negocios_por_cursor_e_simbolo() {
        let f = falsa();
        f.definir_taxa(d("0.001"));
        f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        f.criar_ordem(&pedido("b1", eth(), "1")).unwrap();
        f.criar_ordem(&pedido("a2", btc(), "0.02")).unwrap();
        let todos = f.negocios(&btc(), &Cursor::Inicio).unwrap();
        assert_eq!(todos.len(), 2);
        assert_eq!(todos[0].comissao, d("0.5"));
        assert_eq!(todos[0].ativo_comissao, "USDT");
        let depois = f
            .negocios(&btc(), &Cursor::AposNegocio(todos[0].id_negocio.clone()))
            .unwrap();
        assert_eq!(depois, vec![todos[1].clone()]);
        let fim = f
            .negocios(&btc(), &Cursor::AposNegocio(todos[1].id_negocio.clone()))
            .unwrap();
        assert!(fim.is_empty());
        assert!(matches!(
            f.negocios(&btc(), &Cursor::AposNegocio("nao-existe".into())),
            Err(ErroConsulta::CursorInvalido(_))
        ));
        let ids: Vec<_> = f.fills().iter().map(|f| f.id_negocio.clone()).collect();
        let mut unicos = ids.clone();
        unicos.dedup();
        assert_eq!(ids, unicos);
    }

    #[test]
    fn cancelamento_programado() {
        let f = falsa();
        let mut p = pedido("s1", btc(), "0.01");
        p.tipo = TipoOrdem::StopMercado {
            disparo: d("48000"),
        };
        f.criar_ordem(&p).unwrap();
        f.programar_cancelamento(Cancelamento::LimiteTaxa {
            tentar_apos: Duration::from_secs(7),
        })
        .programar_cancelamento(Cancelamento::Timeout)
        .programar_cancelamento(Cancelamento::CancelarETimeout);
        assert!(matches!(
            f.cancelar_ordem(&btc(), &cid("s1")),
            Err(ErroEnvio::LimiteTaxa { tentar_apos }) if tentar_apos == Duration::from_secs(7)
        ));
        assert_eq!(f.ordens()[0].estado, EstadoRemoto::Aberta);
        assert!(matches!(
            f.cancelar_ordem(&btc(), &cid("s1")),
            Err(ErroEnvio::ResultadoDesconhecido(_))
        ));
        assert_eq!(f.ordens()[0].estado, EstadoRemoto::Aberta);
        assert!(matches!(
            f.cancelar_ordem(&btc(), &cid("s1")),
            Err(ErroEnvio::ResultadoDesconhecido(_))
        ));
        assert_eq!(f.ordens()[0].estado, EstadoRemoto::Cancelada);
        assert_eq!(f.chamadas(Metodo::CancelarOrdem), 3);
        assert!(matches!(
            f.cancelar_ordem(&btc(), &cid("nao-existe")),
            Err(ErroEnvio::Rejeitada {
                codigo: COD_DESCONHECIDA,
                ..
            })
        ));
    }

    #[test]
    fn saldos_candles_relogio_e_conta() {
        let f = falsa();
        f.definir_saldo("USDT", d("1000"), d("0"))
            .definir_saldo("USDT", d("900"), d("100"));
        assert_eq!(
            f.saldos().unwrap(),
            vec![Saldo {
                ativo: "USDT".into(),
                livre: d("900"),
                bloqueado: d("100"),
            }]
        );
        let tf = Timeframe::novo("1h").unwrap();
        let t0 = DateTime::<Utc>::UNIX_EPOCH;
        let c = |i: i64, fechado: bool| {
            let a = t0 + tf.duracao() * i as i32;
            Candle::novo(
                a,
                a + tf.duracao(),
                d("1"),
                d("2"),
                d("1"),
                d("2"),
                d("3"),
                fechado,
            )
            .unwrap()
        };
        f.definir_candles(
            &btc(),
            tf,
            vec![c(0, true), c(1, true), c(2, true), c(3, false)],
        );
        let r = f.candles(&btc(), tf, 2).unwrap();
        assert_eq!(r, vec![c(1, true), c(2, true)]);
        assert_eq!(f.candles(&btc(), tf, 10).unwrap().len(), 3);
        assert!(
            f.candles(&btc(), Timeframe::novo("4h").unwrap(), 2)
                .is_err()
        );
        assert!(f.candles(&eth(), tf, 2).is_err());

        let quando = t0 + tf.duracao() * 5;
        f.definir_agora(quando)
            .definir_conta("binance", "principal");
        let r = f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        assert_eq!(r.fills[0].em, quando);
        assert_eq!(r.fills[0].venue, "binance");
        assert_eq!(r.fills[0].conta, "principal");
        assert_eq!(f.chamadas(Metodo::Saldos), 1);
        assert_eq!(f.chamadas(Metodo::Candles), 4);
    }

    #[test]
    fn estado_remoto_corresponde_a_transicoes_validas_do_dominio() {
        use EstadoRemoto::*;
        for r in [Aberta, Parcial, Preenchida, Cancelada, Expirada, Rejeitada] {
            let local = r.estado_local();
            assert_eq!(local.nome(), format!("{r:?}").to_uppercase());
            // Achado na reconciliação (R13) e resposta direta ao envio.
            assert!(EstadoOrdem::EmConciliacao.pode_ir_para(local), "{r:?}");
            assert_eq!(r.viva(), !local.e_terminal(), "{r:?}");
        }
        for r in [Aberta, Parcial, Preenchida, Rejeitada] {
            assert!(EstadoOrdem::EmEnvio.pode_ir_para(r.estado_local()), "{r:?}");
        }
    }

    #[test]
    fn funciona_como_objeto_dinamico() {
        let f = falsa();
        let x: &dyn Exchange = &f;
        x.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        assert_eq!(x.ordens_abertas(&btc()).unwrap(), vec![]);
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
        assert_eq!(f.chamadas(Metodo::OrdensAbertas), 1);
        assert_eq!(f.chamadas(Metodo::Negocios), 0);
    }

    #[test]
    fn pedido_sai_da_intencao() {
        use autotrade_dominio::{Ambiente, DecisionId, Intencao, NovaIntencao};
        let i = Intencao::nova(NovaIntencao {
            decision_id: DecisionId::novo("d1").unwrap(),
            client_order_id: cid("c1"),
            ambiente: Ambiente::Demo,
            conta: "principal".into(),
            mercado: Mercado::Futuros,
            simbolo: btc(),
            lado: LadoOrdem::Venda,
            tipo: TipoOrdem::StopMercado {
                disparo: d("48000"),
            },
            qtd: d("0.01"),
            reduzir_apenas: true,
            versao_politica: "v1".into(),
            criada_em: DateTime::<Utc>::UNIX_EPOCH,
        })
        .unwrap();
        let p = PedidoOrdem::da_intencao(&i);
        assert_eq!(p.client_order_id, cid("c1"));
        assert_eq!(p.mercado, Mercado::Futuros);
        assert_eq!(p.simbolo, btc());
        assert_eq!(p.lado, LadoOrdem::Venda);
        assert_eq!(p.qtd, d("0.01"));
        assert!(p.reduzir_apenas);
        assert_eq!(
            p.tipo,
            TipoOrdem::StopMercado {
                disparo: d("48000")
            }
        );
    }

    #[test]
    fn ordens_abertas_da_conta_trazem_as_do_robo_e_as_manuais() {
        let f = falsa();
        f.programar(Comportamento::AceitarParcial { qtd: d("0.005") });
        f.criar_ordem(&pedido("a1", btc(), "0.01")).unwrap();
        let m = f.ordem_manual_aberta(&btc(), LadoOrdem::Venda, "LIMIT", d("0.5"), Some(d("120")));
        f.ordem_manual_aberta(&eth(), LadoOrdem::Venda, "LIMIT", d("1"), None);
        let v = f.ordens_abertas_da_conta(&btc()).unwrap();
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!(
            (v[0].client_order_id.as_str(), v[0].tipo.as_str()),
            ("a1", "MARKET")
        );
        assert_eq!(v[1], m);
        assert_eq!(
            (m.preco, m.qtd, m.lado),
            (Some(d("120")), d("0.5"), LadoOrdem::Venda)
        );
        // a manual não aparece na lista estrita do robô
        assert_eq!(f.ordens_abertas(&btc()).unwrap().len(), 1);
        f.fechar_ordem_manual(&m.client_order_id);
        assert_eq!(f.ordens_abertas_da_conta(&btc()).unwrap().len(), 1);

        f.limitar_ordens_abertas(1).falhar_ordens_abertas(1);
        assert!(matches!(
            f.ordens_abertas_da_conta(&btc()),
            Err(ErroConsulta::LimiteTaxa { .. })
        ));
        assert!(matches!(
            f.ordens_abertas_da_conta(&btc()),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert!(f.ordens_abertas_da_conta(&btc()).is_ok());
        assert_eq!(f.chamadas(Metodo::OrdensAbertas), 6);
    }

    // --- futuros (R8.D2) -------------------------------------------------------------------

    fn futuros(id: &str, lado: LadoOrdem, qtd: &str, reduzir: bool) -> PedidoOrdem {
        PedidoOrdem {
            client_order_id: cid(id),
            mercado: Mercado::Futuros,
            simbolo: btc(),
            lado,
            tipo: TipoOrdem::Mercado,
            qtd: d(qtd),
            reduzir_apenas: reduzir,
        }
    }

    fn stop(id: &str, lado: LadoOrdem, qtd: &str, disparo: &str) -> PedidoOrdem {
        PedidoOrdem {
            tipo: TipoOrdem::StopMercado {
                disparo: d(disparo),
            },
            ..futuros(id, lado, qtd, true)
        }
    }

    fn posicao(f: &ExchangeFalsa) -> (Decimal, Decimal) {
        let p = f.posicao_futuros(&btc()).unwrap();
        assert_eq!(p.simbolo, btc());
        (p.qtd, p.entrada)
    }

    fn pnl(r: &RespostaOrdem) -> Decimal {
        r.fills.iter().map(|f| f.pnl_realizado).sum()
    }

    #[test]
    fn futuros_comprado_e_vendido_com_preco_medio_e_pnl_realizado() {
        use LadoOrdem::{Compra, Venda};
        let f = falsa();
        f.definir_preco(&btc(), d("100"));
        assert_eq!(posicao(&f), (d("0"), d("0")));
        let r = f.criar_ordem(&futuros("a", Compra, "2", false)).unwrap();
        assert_eq!(pnl(&r), d("0"));
        f.definir_preco(&btc(), d("200"));
        f.criar_ordem(&futuros("b", Compra, "2", false)).unwrap();
        assert_eq!(posicao(&f), (d("4"), d("150")));
        f.definir_preco(&btc(), d("210"));
        let r = f.criar_ordem(&futuros("c", Venda, "1", false)).unwrap();
        assert_eq!(pnl(&r), d("60"), "(210 − 150) × 1");
        assert_eq!(posicao(&f), (d("3"), d("150")), "reduzir não muda o médio");
        // Passa do zero: realiza os 3 e abre vendido 2 ao preço do fill.
        f.definir_preco(&btc(), d("90"));
        let r = f.criar_ordem(&futuros("d", Venda, "5", false)).unwrap();
        assert_eq!(pnl(&r), d("-180"), "(90 − 150) × 3");
        assert_eq!(posicao(&f), (d("-2"), d("90")));
        f.definir_preco(&btc(), d("80"));
        let r = f.criar_ordem(&futuros("e", Compra, "2", false)).unwrap();
        assert_eq!(pnl(&r), d("20"), "vendido ganha com a queda");
        assert_eq!(posicao(&f), (d("0"), d("0")));
        // O fill de futuros traz o PnL; o spot não mexe na posição de futuros nem tem PnL.
        let r = f.criar_ordem(&pedido("s", btc(), "1")).unwrap();
        assert_eq!(pnl(&r), d("0"));
        assert_eq!(posicao(&f), (d("0"), d("0")));
        assert_eq!(f.fills()[2].pnl_realizado, d("60"));
        // Venda manual em futuros também mexe na posição (a da conta é uma só).
        f.negocio_manual_no_mercado(&btc(), Venda, d("1"), Mercado::Futuros)
            .unwrap();
        assert_eq!(posicao(&f), (d("-1"), d("80")));
        assert_eq!(f.chamadas(Metodo::PosicaoFuturos), 7);
    }

    #[test]
    fn reduce_only_que_nao_reduz_e_recusado_sem_registrar() {
        use LadoOrdem::{Compra, Venda};
        let f = falsa();
        let recusada = |r: Result<RespostaOrdem, ErroEnvio>| {
            assert_eq!(
                r.unwrap_err(),
                ErroEnvio::Rejeitada {
                    codigo: -2022,
                    motivo: "ReduceOnly Order is rejected.".into()
                }
            );
        };
        // Sem posição, nada reduz.
        recusada(f.criar_ordem(&futuros("r1", Venda, "1", true)));
        recusada(f.criar_ordem(&stop("r2", Venda, "1", "45000")));
        assert!(f.ordens().is_empty());
        f.criar_ordem(&futuros("a", Compra, "1", false)).unwrap();
        recusada(f.criar_ordem(&futuros("r3", Compra, "1", true)));
        recusada(f.criar_ordem(&futuros("r4", Venda, "1.5", true)));
        recusada(f.criar_ordem(&stop("r5", Compra, "1", "55000")));
        assert_eq!(f.ordens().len(), 1);
        // A que reduz passa; sem reduceOnly, abrir vendido também.
        f.criar_ordem(&futuros("v", Venda, "0.5", true)).unwrap();
        f.criar_ordem(&futuros("w", Venda, "1.5", false)).unwrap();
        assert_eq!(posicao(&f).0, d("-1"));
        // Vendido: venda reduceOnly aumentaria a posição.
        recusada(f.criar_ordem(&futuros("r6", Venda, "0.5", true)));
        recusada(f.criar_ordem(&stop("r7", Venda, "0.5", "45000")));
        f.criar_ordem(&futuros("x", Compra, "1", true)).unwrap();
        assert_eq!(posicao(&f).0, d("0"));
    }

    #[test]
    fn stop_market_dispara_pela_marcacao_e_nao_pelo_ultimo_preco() {
        use LadoOrdem::{Compra, Venda};
        let f = falsa();
        f.definir_preco(&btc(), d("100"));
        f.criar_ordem(&futuros("a", Compra, "1", false)).unwrap();
        let r = f.criar_ordem(&stop("s", Venda, "1", "95")).unwrap();
        assert_eq!(r.ordem.estado, EstadoRemoto::Aberta);
        assert!(r.fills.is_empty());
        // O último preço cai abaixo do disparo: nada (o stop olha a marcação).
        f.definir_preco(&btc(), d("90"));
        assert!(f.definir_preco_marcacao(&btc(), d("95.01")).is_empty());
        assert_eq!(f.ordens()[1].estado, EstadoRemoto::Aberta);
        let fills = f.definir_preco_marcacao(&btc(), d("95"));
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].client_order_id, cid("s"));
        assert_eq!(fills[0].preco, d("90"), "executa ao último preço");
        assert_eq!(fills[0].pnl_realizado, d("-10"));
        assert_eq!(f.ordens()[1].estado, EstadoRemoto::Preenchida);
        assert_eq!(posicao(&f).0, d("0"));
        assert!(
            f.definir_preco_marcacao(&btc(), d("1")).is_empty(),
            "uma vez só"
        );
        // Vendido: o stop é de compra e dispara com a marcação ≥ disparo.
        f.definir_preco(&btc(), d("100"));
        f.criar_ordem(&futuros("b", Venda, "2", false)).unwrap();
        f.criar_ordem(&stop("t", Compra, "2", "105")).unwrap();
        assert!(f.definir_preco_marcacao(&btc(), d("104.99")).is_empty());
        let fills = f.definir_preco_marcacao(&btc(), d("105"));
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].lado, Compra);
        assert_eq!(fills[0].pnl_realizado, d("0"), "último preço 100 = entrada");
        assert_eq!(posicao(&f).0, d("0"));
        // Stop do spot não dispara pela marcação.
        let mut p = pedido("sp", btc(), "1");
        p.lado = Venda;
        p.tipo = TipoOrdem::StopMercado { disparo: d("95") };
        f.criar_ordem(&p).unwrap();
        assert!(f.definir_preco_marcacao(&btc(), d("1")).is_empty());
        assert_eq!(f.ordens().last().unwrap().estado, EstadoRemoto::Aberta);
    }

    #[test]
    fn stop_disparado_e_cortado_ao_que_reduz_ou_expira_sem_posicao() {
        use LadoOrdem::{Compra, Venda};
        let f = falsa();
        f.definir_preco(&btc(), d("100"));
        f.criar_ordem(&futuros("a", Compra, "1", false)).unwrap();
        f.criar_ordem(&stop("s", Venda, "1", "95")).unwrap();
        // O operador vende 0,4 à mão: o stop só fecha o 0,6 que sobrou.
        f.negocio_manual_no_mercado(&btc(), Venda, d("0.4"), Mercado::Futuros)
            .unwrap();
        let fills = f.definir_preco_marcacao(&btc(), d("94"));
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].qtd, d("0.6"));
        let o = &f.ordens()[1];
        assert_eq!(
            (o.qtd_executada, o.estado),
            (d("0.6"), EstadoRemoto::Expirada)
        );
        assert_eq!(posicao(&f).0, d("0"), "nunca abre o outro lado");
        // Posição zerada à mão antes do disparo: expira sem fill.
        f.criar_ordem(&futuros("b", Compra, "1", false)).unwrap();
        f.criar_ordem(&stop("t", Venda, "1", "95")).unwrap();
        f.negocio_manual_no_mercado(&btc(), Venda, d("1"), Mercado::Futuros)
            .unwrap();
        assert!(f.definir_preco_marcacao(&btc(), d("90")).is_empty());
        let o = f.ordens().last().unwrap().clone();
        assert_eq!(
            (o.qtd_executada, o.estado),
            (d("0"), EstadoRemoto::Expirada)
        );
        assert_eq!(posicao(&f).0, d("0"));
        // Cancelado antes do disparo, não dispara.
        f.criar_ordem(&futuros("c", Compra, "1", false)).unwrap();
        f.criar_ordem(&stop("u", Venda, "1", "95")).unwrap();
        f.cancelar_ordem(&btc(), &cid("u")).unwrap();
        assert!(f.definir_preco_marcacao(&btc(), d("90")).is_empty());
        assert_eq!(posicao(&f).0, d("1"));
        assert_eq!(f.ordens_abertas(&btc()).unwrap(), vec![]);
    }

    #[test]
    fn funding_sai_da_posicao_e_da_marcacao() {
        use LadoOrdem::{Compra, Venda};
        let f = falsa();
        let t = |h: i64| DateTime::<Utc>::UNIX_EPOCH + chrono_horas(h);
        f.definir_preco(&btc(), d("100"))
            .definir_preco(&eth(), d("10"));
        assert_eq!(f.cobrar_funding(&btc(), d("0.0001")), None, "sem posição");
        f.criar_ordem(&futuros("a", Compra, "2", false)).unwrap();
        assert_eq!(f.cobrar_funding(&btc(), d("0.0001")), None, "sem marcação");
        f.definir_preco_marcacao(&btc(), d("100"));
        f.definir_agora(t(0));
        let pago = f.cobrar_funding(&btc(), d("0.0001")).unwrap();
        assert_eq!(pago.valor, d("-0.02"), "comprado paga com taxa positiva");
        assert_eq!((pago.ativo.as_str(), pago.em), ("USDT", t(0)));
        assert_eq!(pago.id_externo, "fund-1");
        f.criar_ordem(&futuros("b", Venda, "5", false)).unwrap();
        f.definir_preco_marcacao(&btc(), d("110"));
        f.definir_agora(t(8));
        let recebido = f.cobrar_funding(&btc(), d("0.0001")).unwrap();
        assert_eq!(recebido.valor, d("0.033"), "vendido 3 recebe");
        let negativa = f.cobrar_funding(&btc(), d("-0.0002")).unwrap();
        assert_eq!(negativa.valor, d("-0.066"), "taxa negativa: vendido paga");
        assert_eq!(f.fundings(&btc(), t(0)).unwrap().len(), 3);
        assert_eq!(f.fundings(&btc(), t(8)).unwrap(), vec![recebido, negativa]);
        assert!(f.fundings(&eth(), t(0)).unwrap().is_empty());
        f.falhar_fundings(1);
        assert!(matches!(
            f.fundings(&btc(), t(0)),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert_eq!(f.fundings(&btc(), t(0)).unwrap().len(), 3);
        assert_eq!(f.chamadas(Metodo::Fundings), 5);
    }

    #[test]
    fn marcacao_e_posicao_com_falhas_programadas() {
        let f = falsa();
        assert_eq!(
            f.preco_marcacao(&btc()),
            Err(ErroConsulta::SimboloDesconhecido(btc()))
        );
        f.definir_preco_marcacao(&btc(), d("123.4"));
        f.falhar_precos_marcacao(1).falhar_posicoes(1);
        assert!(matches!(
            f.preco_marcacao(&btc()),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert_eq!(f.preco_marcacao(&btc()), Ok(d("123.4")));
        assert!(matches!(
            f.posicao_futuros(&btc()),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert_eq!(posicao(&f), (d("0"), d("0")));
        assert_eq!(f.chamadas(Metodo::PrecoMarcacao), 3);
        assert_eq!(f.chamadas(Metodo::PosicaoFuturos), 2);
        // A falha da marcação não toca o último preço, nem a das posições as consultas de ordem.
        assert_eq!(f.preco(&btc()), Ok(d("50000")));
        // Posição que a conta já tinha: lida como está, e o reduceOnly a respeita.
        f.definir_posicao_futuros(&btc(), d("-0.3"), d("51000"));
        assert_eq!(posicao(&f), (d("-0.3"), d("51000")));
        assert!(
            f.criar_ordem(&futuros("r", LadoOrdem::Compra, "0.31", true))
                .is_err()
        );
        let r = f
            .criar_ordem(&futuros("c", LadoOrdem::Compra, "0.3", true))
            .unwrap();
        assert_eq!(pnl(&r), d("300"), "(50000 − 51000) × 0,3 × −1");
        assert_eq!(posicao(&f), (d("0"), d("0")));
    }

    fn chrono_horas(h: i64) -> std::time::Duration {
        std::time::Duration::from_secs(u64::try_from(h).unwrap() * 3600)
    }

    #[test]
    fn preparo_devolve_o_que_a_corretora_aceitou() {
        let f = falsa();
        let p = |f: &ExchangeFalsa, s: &Simbolo| f.preparar_futuros(s, 2).unwrap();
        assert_eq!(
            p(&f, &btc()),
            PreparoFuturos {
                alavancagem: 2,
                margem_isolada: true
            }
        );
        f.limitar_alavancagem(&btc(), 1).recusar_isolada(&eth());
        assert_eq!(p(&f, &btc()).alavancagem, 1);
        assert!(!p(&f, &eth()).margem_isolada);
        assert_eq!(p(&f, &eth()).alavancagem, 2);
        f.falhar_preparos(1);
        assert!(matches!(
            f.preparar_futuros(&btc(), 2),
            Err(ErroConsulta::Indisponivel(_))
        ));
        assert_eq!(f.chamadas(Metodo::PrepararFuturos), 5);
    }

    /// Só o obrigatório do trait: as consultas de futuros caem no padrão.
    struct SoSpot(ExchangeFalsa);

    impl Exchange for SoSpot {
        fn criar_ordem(&self, p: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
            self.0.criar_ordem(p)
        }
        fn consultar_ordem_por_client_id(
            &self,
            s: &Simbolo,
            c: &ClientOrderId,
        ) -> Result<Option<OrdemRemota>, ErroConsulta> {
            self.0.consultar_ordem_por_client_id(s, c)
        }
        fn ordens_abertas(&self, s: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta> {
            self.0.ordens_abertas(s)
        }
        fn negocios(&self, s: &Simbolo, c: &Cursor) -> Result<Vec<Fill>, ErroConsulta> {
            self.0.negocios(s, c)
        }
        fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta> {
            self.0.saldos()
        }
        fn cancelar_ordem(
            &self,
            s: &Simbolo,
            c: &ClientOrderId,
        ) -> Result<RespostaCancelamento, ErroEnvio> {
            self.0.cancelar_ordem(s, c)
        }
        fn candles(
            &self,
            s: &Simbolo,
            t: Timeframe,
            l: usize,
        ) -> Result<Vec<Candle>, ErroConsulta> {
            self.0.candles(s, t, l)
        }
        fn regras_simbolo(&self, s: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta> {
            self.0.regras_simbolo(s)
        }
        fn preco(&self, s: &Simbolo) -> Result<Decimal, ErroConsulta> {
            self.0.preco(s)
        }
    }

    #[test]
    fn consultas_de_futuros_sem_implementacao_sao_erro_e_nao_zero() {
        let x = SoSpot(falsa());
        x.0.definir_preco_marcacao(&btc(), d("1"));
        let nao = |r: Result<(), ErroConsulta>, o_que: &str| {
            assert_eq!(r, Err(ErroConsulta::NaoSuportada(o_que.to_owned())));
        };
        nao(x.preco_marcacao(&btc()).map(drop), "preço de marcação");
        nao(x.posicao_futuros(&btc()).map(drop), "posição de futuros");
        nao(
            x.fundings(&btc(), DateTime::<Utc>::UNIX_EPOCH).map(drop),
            "funding",
        );
        nao(
            x.preparar_futuros(&btc(), 2).map(drop),
            "preparação de futuros",
        );
        assert_eq!(x.0.chamadas(Metodo::PrecoMarcacao), 0);
    }
}
