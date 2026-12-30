//! Corretora paper (R7.D1): ordens a mercado simuladas com o preço real, taxa e slippage, como
//! a `CorretoraPaper` de `referencia/python/robo/corretoras.py`. **Nada é enviado a corretora
//! nenhuma**: candles, preço e regras vêm de outra [`Exchange`] usada só para leitura (`dados`),
//! e as ordens, fills e saldos ficam em memória.
//!
//! - Compra executa a `preço × (1 + slippage)`, venda a `preço × (1 − slippage)`; a taxa é
//!   `qtd × preço executado × taxa` e sai da moeda de cotação (como o Python desconta do caixa).
//! - A quantidade tem de passar nas regras do símbolo (sem arredondar, como o adaptador real);
//!   sem saldo, a ordem é recusada como na Binance (-2010).
//! - Os saldos iniciais vêm de quem cria (a CLI soma o capital inicial e o razão do banco, ver
//!   [`saldos_do_razao`]), então sobrevivem a um reinício. As ordens não: uma intenção que ficou
//!   em `EM_ENVIO` numa queda do processo vai para a reconciliação e, sem a ordem na memória, para
//!   `EM_CONCILIACAO` e o operador, como numa corretora real que não a mostrasse.
//! - O `id_negocio` deriva do `client_order_id` (único por decisão): ids reiniciados do zero
//!   colidiriam com fills já gravados e seriam descartados como repetidos.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use autotrade_armazenamento::Banco;
use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{
    Ambiente, Candle, ClientOrderId, DateTime, Decimal, LadoOrdem, Mercado, Simbolo, TipoOrdem, Utc,
};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, Exchange, Fill, OrdemRemota, PedidoOrdem,
    RegrasSimbolo, RespostaCancelamento, RespostaOrdem, Saldo,
};

use crate::ErroMotor;

/// Venue gravada nos fills do paper: o razão do paper nunca se mistura com o de uma corretora.
pub const VENUE_PAPER: &str = "paper";

const COD_SALDO: i64 = -2010;
const COD_DUPLICADA: i64 = -2010;
const COD_FILTRO: i64 = -1013;
const COD_DESCONHECIDA: i64 = -2011;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParametrosPaper {
    pub ambiente: Ambiente,
    pub conta: String,
    /// Taxa por lado, em % (ex.: 0.1).
    pub taxa_pct: Decimal,
    /// Slippage, em % (ex.: 0.05).
    pub slippage_pct: Decimal,
}

#[derive(Debug, Default)]
struct Estado {
    saldos: BTreeMap<String, Decimal>,
    ordens: Vec<OrdemRemota>,
    fills: Vec<Fill>,
}

type Relogio = Box<dyn Fn() -> DateTime<Utc> + Send + Sync>;

pub struct CorretoraPaper<D: Exchange> {
    dados: D,
    p: ParametrosPaper,
    estado: Mutex<Estado>,
    relogio: Relogio,
}

impl<D: Exchange> CorretoraPaper<D> {
    /// `saldos` livres de partida, por ativo (valores negativos são recusados).
    pub fn nova(
        dados: D,
        p: ParametrosPaper,
        saldos: BTreeMap<String, Decimal>,
    ) -> Result<Self, ErroMotor> {
        if p.taxa_pct < Decimal::ZERO || p.slippage_pct < Decimal::ZERO {
            return Err(ErroMotor::DecisaoInvalida(
                "paper: taxa e slippage não podem ser negativas".into(),
            ));
        }
        if let Some((a, v)) = saldos.iter().find(|(_, v)| **v < Decimal::ZERO) {
            return Err(ErroMotor::DecisaoInvalida(format!(
                "paper: saldo inicial negativo em {a}: {v}"
            )));
        }
        Ok(CorretoraPaper {
            dados,
            p,
            estado: Mutex::new(Estado {
                saldos,
                ..Estado::default()
            }),
            relogio: Box::new(Utc::now),
        })
    }

    pub fn com_relogio(mut self, r: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        self.relogio = Box::new(r);
        self
    }

    /// A corretora de onde vêm os dados (para os testes conferirem que nada foi enviado a ela).
    pub fn dados(&self) -> &D {
        &self.dados
    }

    fn estado(&self) -> MutexGuard<'_, Estado> {
        // Um pânico com a trava tomada não deixa o estado pela metade: cada operação só grava
        // depois de todas as conferências.
        self.estado.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn saldo(e: &Estado, ativo: &str) -> Decimal {
        e.saldos.get(ativo).copied().unwrap_or(Decimal::ZERO)
    }
}

fn recusa(codigo: i64, motivo: impl Into<String>) -> ErroEnvio {
    ErroEnvio::Rejeitada {
        codigo,
        motivo: motivo.into(),
    }
}

/// Erro de leitura dos dados durante a criação: nada foi executado.
fn erro_dados(o: &str, e: ErroConsulta) -> ErroEnvio {
    match e {
        ErroConsulta::LimiteTaxa { tentar_apos } => ErroEnvio::LimiteTaxa { tentar_apos },
        e => recusa(0, format!("não enviada: paper sem {o}: {e}")),
    }
}

impl<D: Exchange> Exchange for CorretoraPaper<D> {
    fn criar_ordem(&self, pedido: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        if pedido.mercado != Mercado::Spot {
            return Err(recusa(0, "não enviada: paper só no spot (futuros na R8)"));
        }
        if pedido.tipo != TipoOrdem::Mercado || pedido.reduzir_apenas {
            return Err(recusa(0, "não enviada: paper só com ordem a mercado"));
        }
        if pedido.qtd <= Decimal::ZERO {
            return Err(recusa(0, "não enviada: quantidade deve ser maior que zero"));
        }
        if self
            .estado()
            .ordens
            .iter()
            .any(|o| o.client_order_id == pedido.client_order_id)
        {
            return Err(recusa(COD_DUPLICADA, "Duplicate order sent."));
        }
        let regras = self
            .dados
            .regras_simbolo(&pedido.simbolo)
            .map_err(|e| erro_dados("regras", e))?;
        regras
            .conferir_qtd(pedido.qtd)
            .map_err(|e| recusa(COD_FILTRO, format!("Filter failure: LOT_SIZE ({e})")))?;
        let preco = self
            .dados
            .preco(&pedido.simbolo)
            .map_err(|e| erro_dados("preço", e))?;
        let cem = Decimal::ONE_HUNDRED;
        let slip = self.p.slippage_pct / cem;
        let executado = match pedido.lado {
            LadoOrdem::Compra => preco * (Decimal::ONE + slip),
            LadoOrdem::Venda => preco * (Decimal::ONE - slip),
        };
        let valor = pedido.qtd * executado;
        if !regras.nocional_minimo.is_zero() && valor < regras.nocional_minimo {
            return Err(recusa(COD_FILTRO, "Filter failure: NOTIONAL"));
        }
        let comissao = valor * self.p.taxa_pct / cem;
        let base = pedido.simbolo.base().to_owned();
        let cotacao = pedido.simbolo.cotacao().to_owned();
        let em = (self.relogio)();

        let mut e = self.estado();
        // Débitos primeiro: sem saldo, nada muda.
        let (debito_ativo, debito) = match pedido.lado {
            LadoOrdem::Compra => (cotacao.clone(), valor + comissao),
            LadoOrdem::Venda => (base.clone(), pedido.qtd),
        };
        if Self::saldo(&e, &debito_ativo) < debito
            || (pedido.lado == LadoOrdem::Venda && Self::saldo(&e, &cotacao) + valor < comissao)
        {
            return Err(recusa(
                COD_SALDO,
                "Account has insufficient balance for requested action.",
            ));
        }
        let (mais, menos) = match pedido.lado {
            LadoOrdem::Compra => ((base, pedido.qtd), (cotacao.clone(), valor)),
            LadoOrdem::Venda => ((cotacao.clone(), valor), (base, pedido.qtd)),
        };
        *e.saldos.entry(mais.0).or_default() += mais.1;
        *e.saldos.entry(menos.0).or_default() -= menos.1;
        *e.saldos.entry(cotacao.clone()).or_default() -= comissao;

        let cid = pedido.client_order_id.como_str();
        let ordem = OrdemRemota {
            client_order_id: pedido.client_order_id.clone(),
            id_externo: format!("paper-{cid}"),
            mercado: pedido.mercado,
            simbolo: pedido.simbolo.clone(),
            lado: pedido.lado,
            tipo: pedido.tipo,
            qtd: pedido.qtd,
            qtd_executada: pedido.qtd,
            estado: EstadoRemoto::Preenchida,
        };
        let fill = Fill {
            venue: VENUE_PAPER.to_owned(),
            ambiente: self.p.ambiente,
            conta: self.p.conta.clone(),
            mercado: pedido.mercado,
            simbolo: pedido.simbolo.clone(),
            id_ordem: ordem.id_externo.clone(),
            client_order_id: pedido.client_order_id.clone(),
            id_negocio: format!("{cid}-1"),
            lado: pedido.lado,
            qtd: pedido.qtd,
            preco: executado,
            comissao,
            ativo_comissao: cotacao,
            pnl_realizado: Decimal::ZERO,
            em,
        };
        e.ordens.push(ordem.clone());
        e.fills.push(fill.clone());
        Ok(RespostaOrdem {
            ordem,
            fills: vec![fill],
        })
    }

    fn consultar_ordem_por_client_id(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        Ok(self
            .estado()
            .ordens
            .iter()
            .find(|o| o.simbolo == *simbolo && o.client_order_id == *client_order_id)
            .cloned())
    }

    /// Ordens a mercado do paper executam na hora: nunca há ordem aberta.
    fn ordens_abertas(&self, _simbolo: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        Ok(Vec::new())
    }

    fn negocios(&self, simbolo: &Simbolo, desde: &Cursor) -> Result<Vec<Fill>, ErroConsulta> {
        let e = self.estado();
        let inicio = match desde {
            Cursor::Inicio => 0,
            Cursor::AposNegocio(id) => {
                e.fills
                    .iter()
                    .position(|f| f.id_negocio == *id)
                    .ok_or_else(|| ErroConsulta::CursorInvalido(id.clone()))?
                    + 1
            }
        };
        Ok(e.fills[inicio..]
            .iter()
            .filter(|f| f.simbolo == *simbolo)
            .cloned()
            .collect())
    }

    fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta> {
        Ok(self
            .estado()
            .saldos
            .iter()
            .filter(|(_, v)| !v.is_zero())
            .map(|(a, v)| Saldo {
                ativo: a.clone(),
                livre: *v,
                bloqueado: Decimal::ZERO,
            })
            .collect())
    }

    /// Não há ordem viva para cancelar (ver [`CorretoraPaper::ordens_abertas`]).
    fn cancelar_ordem(
        &self,
        _simbolo: &Simbolo,
        _client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio> {
        Err(recusa(COD_DESCONHECIDA, "Unknown order sent."))
    }

    fn candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        limite: usize,
    ) -> Result<Vec<Candle>, ErroConsulta> {
        self.dados.candles(simbolo, timeframe, limite)
    }

    fn regras_simbolo(&self, simbolo: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta> {
        self.dados.regras_simbolo(simbolo)
    }

    fn preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        self.dados.preco(simbolo)
    }
}

/// Saldos de partida do paper: `capital_inicial` em `cotacao` mais tudo o que o razão do banco
/// já lançou para a venue paper, ambiente e conta (fills de execuções anteriores).
pub fn saldos_do_razao(
    banco: &Banco,
    ambiente: Ambiente,
    conta: &str,
    cotacao: &str,
    capital_inicial: Decimal,
) -> Result<BTreeMap<String, Decimal>, ErroMotor> {
    let mut s = BTreeMap::new();
    s.insert(cotacao.to_owned(), capital_inicial);
    for l in banco.lancamentos()? {
        if l.venue == VENUE_PAPER && l.ambiente == ambiente && l.conta == conta {
            *s.entry(l.ativo).or_default() += l.valor;
        }
    }
    Ok(s)
}
