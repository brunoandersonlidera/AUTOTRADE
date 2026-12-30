//! Corretora falsa, em memória e sem rede, programável por chamada.
//!
//! Cada `criar_ordem` consome o próximo [`Comportamento`] da fila (vazia = [`Comportamento::Aceitar`]);
//! cada `cancelar_ordem` consome o próximo [`Cancelamento`]. Todas as chamadas são contadas por
//! [`Metodo`], inclusive as que falham. Como na Binance, um `client_order_id` já usado é recusado
//! (código -2010), o que torna visível no teste qualquer reenvio.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{
    Ambiente, Candle, ClientOrderId, DateTime, Decimal, LadoOrdem, Mercado, Simbolo, TipoOrdem, Utc,
};

use crate::Exchange;
use crate::tipos::{
    Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, Fill, OrdemAbertaConta, OrdemRemota,
    PedidoOrdem, RegrasSimbolo, RespostaCancelamento, RespostaOrdem, Saldo,
};

/// Códigos e mensagens no estilo da Binance, para os testes do motor lerem algo realista.
const COD_FILTRO: i64 = -1013;
const COD_DUPLICADA: i64 = -2010;
const COD_DESCONHECIDA: i64 = -2011;
const COD_SIMBOLO: i64 = -1121;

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
        f.programar_cancelamento(Cancelamento::Timeout)
            .programar_cancelamento(Cancelamento::CancelarETimeout);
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
        assert_eq!(f.chamadas(Metodo::CancelarOrdem), 2);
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
}
