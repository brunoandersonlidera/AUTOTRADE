//! `GET /fapi/v1/exchangeInfo` (sem `symbol`: a resposta traz todos os contratos) e as regras
//! do contrato. A conferir: os nomes dos campos e a lista de filtros. Lidos: `PRICE_FILTER`
//! (`minPrice`, `maxPrice`, `tickSize`), `LOT_SIZE` e `MARKET_LOT_SIZE` (`minQty`, `maxQty`,
//! `stepSize`) e `MIN_NOTIONAL` (campo `notional`, diferente do spot). Conhecidos só pelo nome:
//! `MAX_NUM_ORDERS`, `MAX_NUM_ALGO_ORDERS` e `PERCENT_PRICE`. Qualquer outro `filterType`
//! bloqueia ordens, como no spot.

use autotrade_dominio::{Decimal, Simbolo};
use autotrade_exchange::RegrasSimbolo;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::ClienteFuturos;
use crate::http::ErroBinance;
use crate::info::{FiltroLote, FiltroPreco, dec, lote_combinado};
use crate::nome_binance;

const CONHECIDOS_SO_NOME: [&str; 3] = ["MAX_NUM_ORDERS", "MAX_NUM_ALGO_ORDERS", "PERCENT_PRICE"];

/// O que a Binance diz de um contrato de futuros USDⓈ-M.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoFuturos {
    pub simbolo: Simbolo,
    /// Nome na Binance (ex.: `BTCUSDT`).
    pub nome: String,
    /// `TRADING`, `PENDING_TRADING`, `SETTLING`… (texto da corretora).
    pub status: String,
    /// `PERPETUAL`, `CURRENT_QUARTER`… (texto da corretora).
    pub tipo_contrato: String,
    /// Ativo da margem (`marginAsset`).
    pub ativo_margem: String,
    pub tipos_ordem: Vec<String>,
    pub preco: Option<FiltroPreco>,
    pub lote: Option<FiltroLote>,
    pub lote_mercado: Option<FiltroLote>,
    /// `MIN_NOTIONAL.notional`.
    pub nocional_minimo: Option<Decimal>,
    pub outros_conhecidos: Vec<String>,
    pub desconhecidos: Vec<String>,
}

impl InfoFuturos {
    /// Regras para a interface `Exchange`: lote de `LOT_SIZE` ∩ `MARKET_LOT_SIZE` (o robô só
    /// manda ordem a mercado e stop a mercado), passo de preço de `PRICE_FILTER` e o
    /// `MIN_NOTIONAL`. Sem `LOT_SIZE` ou sem `PRICE_FILTER`, recusa.
    pub fn regras(&self) -> Result<RegrasSimbolo, ErroBinance> {
        let invalida = |m: &str| ErroBinance::RespostaInvalida(format!("{} {m}", self.nome));
        let lote = self.lote.as_ref().ok_or_else(|| invalida("sem LOT_SIZE"))?;
        let preco = self
            .preco
            .as_ref()
            .ok_or_else(|| invalida("sem PRICE_FILTER"))?;
        let (qtd_minima, qtd_maxima, passo_qtd) =
            lote_combinado(&self.nome, lote, self.lote_mercado.as_ref())?;
        Ok(RegrasSimbolo {
            simbolo: self.simbolo.clone(),
            qtd_minima,
            qtd_maxima,
            passo_qtd,
            passo_preco: preco.passo,
            nocional_minimo: self.nocional_minimo.unwrap_or(Decimal::ZERO),
        })
    }

    /// Por que o contrato não pode receber ordem agora, se for o caso.
    pub fn bloqueio(&self) -> Option<String> {
        if self.status != "TRADING" {
            return Some(format!("{} em {}", self.nome, self.status));
        }
        if self.tipo_contrato != "PERPETUAL" {
            return Some(format!(
                "{} não é perpétuo ({})",
                self.nome, self.tipo_contrato
            ));
        }
        if self.ativo_margem != self.simbolo.cotacao() {
            return Some(format!(
                "{} com margem em {}, não em {}",
                self.nome,
                self.ativo_margem,
                self.simbolo.cotacao()
            ));
        }
        for tipo in ["MARKET", "STOP_MARKET"] {
            if !self.tipos_ordem.iter().any(|t| t == tipo) {
                return Some(format!("{} não aceita ordem {tipo}", self.nome));
            }
        }
        if !self.desconhecidos.is_empty() {
            return Some(format!(
                "{} com filtro desconhecido: {}",
                self.nome,
                self.desconhecidos.join(", ")
            ));
        }
        None
    }

    /// Por que um preço (o disparo do stop) não passa no `PRICE_FILTER`, se for o caso. Zero
    /// desliga cada regra.
    pub fn preco_fora(&self, preco: Decimal) -> Option<String> {
        let Some(f) = &self.preco else {
            return Some("sem PRICE_FILTER".to_owned());
        };
        if !f.passo.is_zero() && !(preco % f.passo).is_zero() {
            return Some(format!("{preco} fora do passo {}", f.passo));
        }
        if !f.minimo.is_zero() && preco < f.minimo {
            return Some(format!("{preco} abaixo do mínimo {}", f.minimo));
        }
        if !f.maximo.is_zero() && preco > f.maximo {
            return Some(format!("{preco} acima do máximo {}", f.maximo));
        }
        None
    }
}

#[derive(Deserialize)]
struct InfoBruta {
    symbols: Vec<ContratoBruto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ContratoBruto {
    symbol: String,
    status: String,
    #[serde(default)]
    contract_type: String,
    base_asset: String,
    quote_asset: String,
    #[serde(default)]
    margin_asset: String,
    #[serde(default)]
    order_types: Vec<String>,
    #[serde(default)]
    filters: Vec<Map<String, Value>>,
}

impl ClienteFuturos {
    /// O contrato do par (`GET /fapi/v1/exchangeInfo`). A resposta precisa trazê-lo, com a
    /// mesma base e cotação.
    pub fn info_contrato(&self, simbolo: &Simbolo) -> Result<InfoFuturos, ErroBinance> {
        let nome = nome_binance(simbolo);
        let bruta: InfoBruta = self.cli.get("/fapi/v1/exchangeInfo", &[])?;
        let c = bruta
            .symbols
            .into_iter()
            .find(|c| c.symbol == nome)
            .ok_or_else(|| ErroBinance::SimboloDesconhecido(nome.clone()))?;
        if c.base_asset != simbolo.base() || c.quote_asset != simbolo.cotacao() {
            return Err(ErroBinance::RespostaInvalida(format!(
                "{nome} veio como {}/{}",
                c.base_asset, c.quote_asset
            )));
        }
        converter(simbolo.clone(), c)
    }
}

fn converter(simbolo: Simbolo, c: ContratoBruto) -> Result<InfoFuturos, ErroBinance> {
    let mut i = InfoFuturos {
        simbolo,
        nome: c.symbol,
        status: c.status,
        tipo_contrato: c.contract_type,
        ativo_margem: c.margin_asset,
        tipos_ordem: c.order_types,
        preco: None,
        lote: None,
        lote_mercado: None,
        nocional_minimo: None,
        outros_conhecidos: Vec::new(),
        desconhecidos: Vec::new(),
    };
    for bruto in &c.filters {
        let tipo = bruto
            .get("filterType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let nome = i.nome.clone();
        let ctx = |m: String| ErroBinance::RespostaInvalida(format!("{nome} {tipo}: {m}"));
        match tipo {
            "PRICE_FILTER" => {
                i.preco = Some(FiltroPreco {
                    minimo: dec(bruto, "minPrice").map_err(ctx)?,
                    maximo: dec(bruto, "maxPrice").map_err(ctx)?,
                    passo: dec(bruto, "tickSize").map_err(ctx)?,
                });
            }
            "LOT_SIZE" | "MARKET_LOT_SIZE" => {
                let lote = FiltroLote {
                    minimo: dec(bruto, "minQty").map_err(ctx)?,
                    maximo: dec(bruto, "maxQty").map_err(ctx)?,
                    passo: dec(bruto, "stepSize").map_err(ctx)?,
                };
                if tipo == "LOT_SIZE" {
                    i.lote = Some(lote);
                } else {
                    i.lote_mercado = Some(lote);
                }
            }
            "MIN_NOTIONAL" => {
                i.nocional_minimo = Some(dec(bruto, "notional").map_err(ctx)?);
            }
            t if CONHECIDOS_SO_NOME.contains(&t) => i.outros_conhecidos.push(t.to_owned()),
            outro => i.desconhecidos.push(if outro.is_empty() {
                "(sem filterType)".to_owned()
            } else {
                outro.to_owned()
            }),
        }
    }
    Ok(i)
}
