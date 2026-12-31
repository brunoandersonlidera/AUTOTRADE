//! `GET /api/v3/exchangeInfo` (peso 20) e os filtros do símbolo.
//!
//! Lista de filtros de símbolo da documentação conferida em 30/12/2026 (página "Filters",
//! modificada em 28/12/2026): PRICE_FILTER, PERCENT_PRICE, PERCENT_PRICE_BY_SIDE, LOT_SIZE,
//! MIN_NOTIONAL, NOTIONAL, ICEBERG_PARTS, MARKET_LOT_SIZE, MAX_NUM_ORDERS, MAX_NUM_ALGO_ORDERS,
//! MAX_NUM_ICEBERG_ORDERS, MAX_POSITION, TRAILING_DELTA, MAX_NUM_ORDER_AMENDS,
//! MAX_NUM_ORDER_LISTS e T_PLUS_SELL. Qualquer outro `filterType` vai para
//! [`FiltrosSimbolo::desconhecidos`]: a R6.D3 bloqueia ordens enquanto houver algum.

use autotrade_dominio::{Decimal, Simbolo};
use autotrade_exchange::RegrasSimbolo;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::http::{ClienteBinance, ErroBinance};
use crate::nome_binance;

/// `PRICE_FILTER`. Zero desliga cada regra (mínimo, máximo, passo), como diz a documentação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiltroPreco {
    pub minimo: Decimal,
    pub maximo: Decimal,
    pub passo: Decimal,
}

/// `LOT_SIZE` ou `MARKET_LOT_SIZE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiltroLote {
    pub minimo: Decimal,
    pub maximo: Decimal,
    pub passo: Decimal,
}

/// `NOTIONAL` ou o antigo `MIN_NOTIONAL` (que não tem máximo e usa `applyToMarket`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FiltroNocional {
    pub minimo: Decimal,
    pub minimo_vale_a_mercado: bool,
    pub maximo: Option<Decimal>,
    pub maximo_vale_a_mercado: bool,
    /// Minutos do preço médio usado para ordens a mercado (0 = último preço).
    pub minutos_preco_medio: u32,
}

/// Filtros do símbolo, já em `Decimal`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FiltrosSimbolo {
    pub preco: Option<FiltroPreco>,
    pub lote: Option<FiltroLote>,
    pub lote_mercado: Option<FiltroLote>,
    pub nocional: Option<FiltroNocional>,
    pub min_nocional: Option<FiltroNocional>,
    /// `MAX_POSITION`: limite de base livre + travada + compras abertas.
    pub posicao_maxima: Option<Decimal>,
    /// Conhecidos e lidos só pelo nome (não limitam o tamanho de uma ordem a mercado deste robô
    /// ou ainda não são usados): os de preço percentual, iceberg, contagem de ordens, trailing.
    pub outros_conhecidos: Vec<String>,
    /// `filterType` fora da lista conferida em 30/12/2026.
    pub desconhecidos: Vec<String>,
}

/// O que a Binance diz de um par spot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoSimbolo {
    pub simbolo: Simbolo,
    /// Nome na Binance (ex.: `BTCUSDT`).
    pub nome: String,
    /// `TRADING`, `HALT`, `BREAK`, `CANCEL_ONLY`… (texto da corretora).
    pub status: String,
    pub spot_permitido: bool,
    pub tipos_ordem: Vec<String>,
    pub filtros: FiltrosSimbolo,
}

impl InfoSimbolo {
    /// Aceita ordens novas no spot agora.
    pub fn negociavel(&self) -> bool {
        self.status == "TRADING" && self.spot_permitido
    }

    /// As regras de uma ordem **a mercado** (o único tipo enviado no spot), no formato da
    /// interface `Exchange` (R6.D3; página "Filters" conferida em 30/12/2026):
    /// - lote: `LOT_SIZE` e, se houver, `MARKET_LOT_SIZE` ("the quantity rules for MARKET
    ///   orders") ao mesmo tempo: o maior mínimo, o menor máximo e o passo mais grosso (zero
    ///   desliga a regra). Passos em que um não é múltiplo do outro: recusa;
    /// - passo de preço de `PRICE_FILTER`;
    /// - mínimo nocional: o maior entre `NOTIONAL` com `applyMinToMarket` e `MIN_NOTIONAL` com
    ///   `applyToMarket` (0 se nenhum vale para ordem a mercado).
    ///
    /// Sem `LOT_SIZE` ou sem `PRICE_FILTER`, recusa: não há como validar.
    pub fn regras(&self) -> Result<RegrasSimbolo, ErroBinance> {
        let invalida = |m: &str| ErroBinance::RespostaInvalida(format!("{} {m}", self.nome));
        let lote = self
            .filtros
            .lote
            .as_ref()
            .ok_or_else(|| invalida("sem LOT_SIZE"))?;
        let preco = self
            .filtros
            .preco
            .as_ref()
            .ok_or_else(|| invalida("sem PRICE_FILTER"))?;
        let (minimo, maximo, passo) =
            lote_combinado(&self.nome, lote, self.filtros.lote_mercado.as_ref())?;
        let nocional_minimo = [
            self.filtros
                .nocional
                .as_ref()
                .filter(|n| n.minimo_vale_a_mercado),
            self.filtros
                .min_nocional
                .as_ref()
                .filter(|n| n.minimo_vale_a_mercado),
        ]
        .into_iter()
        .flatten()
        .map(|n| n.minimo)
        .max()
        .unwrap_or(Decimal::ZERO);
        Ok(RegrasSimbolo {
            simbolo: self.simbolo.clone(),
            qtd_minima: minimo,
            qtd_maxima: maximo,
            passo_qtd: passo,
            passo_preco: preco.passo,
            nocional_minimo,
        })
    }

    /// Máximo nocional que vale para ordem a mercado (`NOTIONAL` com `applyMaxToMarket`).
    pub fn nocional_maximo_a_mercado(&self) -> Option<Decimal> {
        self.filtros
            .nocional
            .as_ref()
            .filter(|n| n.maximo_vale_a_mercado)
            .and_then(|n| n.maximo)
            .filter(|m| !m.is_zero())
    }

    /// Por que este par não pode receber ordem a mercado agora, se for o caso: status,
    /// spot, tipo `MARKET` e filtro desconhecido (não há como saber se é relevante, então
    /// bloqueia).
    pub fn bloqueio_a_mercado(&self) -> Option<String> {
        if self.status != "TRADING" {
            return Some(format!("{} em {}", self.nome, self.status));
        }
        if !self.spot_permitido {
            return Some(format!("{} sem negociação spot", self.nome));
        }
        if !self.tipos_ordem.iter().any(|t| t == "MARKET") {
            return Some(format!("{} não aceita ordem MARKET", self.nome));
        }
        if !self.filtros.desconhecidos.is_empty() {
            return Some(format!(
                "{} com filtro desconhecido: {}",
                self.nome,
                self.filtros.desconhecidos.join(", ")
            ));
        }
        None
    }
}

/// `LOT_SIZE` e, se houver, `MARKET_LOT_SIZE` ao mesmo tempo (mínimo, máximo, passo): o maior
/// mínimo, o menor máximo e o passo mais grosso, com zero desligando a regra. Passos em que um
/// não é múltiplo do outro: recusa. Vale para o spot e para futuros (R8.D4).
pub(crate) fn lote_combinado(
    nome: &str,
    lote: &FiltroLote,
    mercado: Option<&FiltroLote>,
) -> Result<(Decimal, Decimal, Decimal), ErroBinance> {
    let (mut minimo, mut maximo, mut passo) = (lote.minimo, lote.maximo, lote.passo);
    if let Some(m) = mercado {
        minimo = minimo.max(m.minimo);
        maximo = match (maximo.is_zero(), m.maximo.is_zero()) {
            (true, _) => m.maximo,
            (false, true) => maximo,
            (false, false) => maximo.min(m.maximo),
        };
        passo = match (passo.is_zero(), m.passo.is_zero()) {
            (true, _) => m.passo,
            (false, true) => passo,
            (false, false) => {
                let (fino, grosso) = (passo.min(m.passo), passo.max(m.passo));
                if !(grosso % fino).is_zero() {
                    return Err(ErroBinance::RespostaInvalida(format!(
                        "{nome} passos incompatíveis: LOT_SIZE {passo}, MARKET_LOT_SIZE {}",
                        m.passo
                    )));
                }
                grosso
            }
        };
    }
    Ok((minimo, maximo, passo))
}

/// Todos os pares da resposta, e os nomes que não viraram [`Simbolo`] (ativo com caractere
/// fora de `A-Z0-9`, por exemplo). Os ignorados ficam fora da seleção automática.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Catalogo {
    pub simbolos: Vec<InfoSimbolo>,
    pub ignorados: Vec<String>,
}

#[derive(Deserialize)]
struct InfoBruta {
    symbols: Vec<SimboloBruto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SimboloBruto {
    symbol: String,
    status: String,
    base_asset: String,
    quote_asset: String,
    #[serde(default)]
    is_spot_trading_allowed: bool,
    #[serde(default)]
    order_types: Vec<String>,
    #[serde(default)]
    filters: Vec<Map<String, Value>>,
}

const CONHECIDOS_SO_NOME: [&str; 10] = [
    "PERCENT_PRICE",
    "PERCENT_PRICE_BY_SIDE",
    "ICEBERG_PARTS",
    "MAX_NUM_ORDERS",
    "MAX_NUM_ALGO_ORDERS",
    "MAX_NUM_ICEBERG_ORDERS",
    "TRAILING_DELTA",
    "MAX_NUM_ORDER_AMENDS",
    "MAX_NUM_ORDER_LISTS",
    "T_PLUS_SELL",
];

impl ClienteBinance {
    /// Todos os pares (`GET /api/v3/exchangeInfo`, sem parâmetros).
    pub fn info_simbolos(&self) -> Result<Catalogo, ErroBinance> {
        let bruta: InfoBruta = self.get("/api/v3/exchangeInfo", &[])?;
        let mut cat = Catalogo {
            simbolos: Vec::with_capacity(bruta.symbols.len()),
            ignorados: Vec::new(),
        };
        for s in bruta.symbols {
            match Simbolo::novo(&s.base_asset, &s.quote_asset) {
                Ok(simbolo) => cat.simbolos.push(converter(simbolo, s)?),
                Err(_) => cat.ignorados.push(s.symbol),
            }
        }
        Ok(cat)
    }

    /// Um par (`GET /api/v3/exchangeInfo?symbol=…`). A resposta precisa ser deste par.
    pub fn info_simbolo(&self, simbolo: &Simbolo) -> Result<InfoSimbolo, ErroBinance> {
        let nome = nome_binance(simbolo);
        let bruta: InfoBruta = self.get("/api/v3/exchangeInfo", &[("symbol", nome.clone())])?;
        let s = bruta
            .symbols
            .into_iter()
            .find(|s| s.symbol == nome)
            .ok_or_else(|| ErroBinance::RespostaInvalida(format!("{nome} fora da resposta")))?;
        if s.base_asset != simbolo.base() || s.quote_asset != simbolo.cotacao() {
            return Err(ErroBinance::RespostaInvalida(format!(
                "{nome} veio como {}/{}",
                s.base_asset, s.quote_asset
            )));
        }
        converter(simbolo.clone(), s)
    }
}

fn converter(simbolo: Simbolo, s: SimboloBruto) -> Result<InfoSimbolo, ErroBinance> {
    let mut f = FiltrosSimbolo::default();
    for bruto in &s.filters {
        let tipo = bruto
            .get("filterType")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let ctx = |m: String| ErroBinance::RespostaInvalida(format!("{} {tipo}: {m}", s.symbol));
        match tipo {
            "PRICE_FILTER" => {
                f.preco = Some(FiltroPreco {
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
                    f.lote = Some(lote);
                } else {
                    f.lote_mercado = Some(lote);
                }
            }
            "NOTIONAL" => {
                f.nocional = Some(FiltroNocional {
                    minimo: dec(bruto, "minNotional").map_err(ctx)?,
                    minimo_vale_a_mercado: booleano(bruto, "applyMinToMarket").map_err(ctx)?,
                    maximo: Some(dec(bruto, "maxNotional").map_err(ctx)?),
                    maximo_vale_a_mercado: booleano(bruto, "applyMaxToMarket").map_err(ctx)?,
                    minutos_preco_medio: inteiro(bruto, "avgPriceMins").map_err(ctx)?,
                });
            }
            "MIN_NOTIONAL" => {
                f.min_nocional = Some(FiltroNocional {
                    minimo: dec(bruto, "minNotional").map_err(ctx)?,
                    minimo_vale_a_mercado: booleano(bruto, "applyToMarket").map_err(ctx)?,
                    maximo: None,
                    maximo_vale_a_mercado: false,
                    minutos_preco_medio: inteiro(bruto, "avgPriceMins").map_err(ctx)?,
                });
            }
            "MAX_POSITION" => {
                f.posicao_maxima = Some(dec(bruto, "maxPosition").map_err(ctx)?);
            }
            t if CONHECIDOS_SO_NOME.contains(&t) => f.outros_conhecidos.push(t.to_owned()),
            outro => f.desconhecidos.push(if outro.is_empty() {
                "(sem filterType)".to_owned()
            } else {
                outro.to_owned()
            }),
        }
    }
    Ok(InfoSimbolo {
        simbolo,
        nome: s.symbol,
        status: s.status,
        spot_permitido: s.is_spot_trading_allowed,
        tipos_ordem: s.order_types,
        filtros: f,
    })
}

pub(crate) fn dec(m: &Map<String, Value>, campo: &str) -> Result<Decimal, String> {
    let v = m.get(campo).ok_or_else(|| format!("sem {campo}"))?;
    v.as_str()
        .and_then(|s| s.parse::<Decimal>().ok())
        .filter(|d| *d >= Decimal::ZERO)
        .ok_or_else(|| format!("{campo} não é decimal ≥ 0 em texto"))
}

fn booleano(m: &Map<String, Value>, campo: &str) -> Result<bool, String> {
    m.get(campo)
        .and_then(Value::as_bool)
        .ok_or_else(|| format!("{campo} não é booleano"))
}

fn inteiro(m: &Map<String, Value>, campo: &str) -> Result<u32, String> {
    m.get(campo)
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("{campo} não é inteiro"))
}
