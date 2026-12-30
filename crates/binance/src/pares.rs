//! Seleção de pares `auto` (igual a `selecionar_pares` de `robo/dados.py`).
//!
//! Candidatos: par negociável no spot (`TRADING` e `isSpotTradingAllowed`), na moeda de
//! cotação, sem stablecoins e sem tokens alavancados (base que termina em UP, DOWN, BULL ou
//! BEAR, sem ser só o sufixo). Ordem: volume em cotação das últimas 24 h (`quoteVolume` de
//! `GET /api/v3/ticker/24hr`), do maior para o menor; empate pelo nome, para o resultado não
//! depender da ordem da resposta (no Python, a ordem do dicionário do ccxt). Candidato sem
//! ticker fica de fora, como no Python.
//!
//! O ticker vai sem `symbols` (peso 80, um pedido só): com ~400 candidatos, pedir em lotes de
//! 100 custaria 4 × 40 = 160 (pesos da documentação conferida em 30/12/2026).

use std::cmp::Reverse;
use std::collections::HashMap;

use autotrade_dominio::{Decimal, Simbolo, config::Pares};
use serde::Deserialize;

use crate::http::{ClienteBinance, ErroBinance};
use crate::info::InfoSimbolo;

/// Bases fora da seleção automática (`EXCLUIR_BASES` de `robo/dados.py`).
pub const BASES_EXCLUIDAS: [&str; 12] = [
    "USDC", "FDUSD", "TUSD", "BUSD", "DAI", "USDP", "EUR", "USDE", "PAXG", "XUSD", "USD1", "BFUSD",
];

/// Sufixos de tokens alavancados (`EXCLUIR_SUFIXOS` de `robo/dados.py`).
pub const SUFIXOS_ALAVANCADOS: [&str; 4] = ["UP", "DOWN", "BULL", "BEAR"];

/// O par entra na seleção automática para esta moeda de cotação.
pub fn candidato_auto(i: &InfoSimbolo, cotacao: &str) -> bool {
    let base = i.simbolo.base();
    i.negociavel()
        && i.simbolo.cotacao() == cotacao
        && !BASES_EXCLUIDAS.contains(&base)
        && !SUFIXOS_ALAVANCADOS
            .iter()
            .any(|s| base.ends_with(s) && base != *s)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ticker {
    symbol: String,
    #[serde(default)]
    quote_volume: Option<String>,
}

impl ClienteBinance {
    /// Os pares a operar: a lista da configuração como está, ou os `top_n` candidatos por
    /// volume quando `pares = "auto"`.
    pub fn selecionar_pares(
        &self,
        pares: &Pares,
        cotacao: &str,
        top_n: usize,
    ) -> Result<Vec<Simbolo>, ErroBinance> {
        if let Pares::Lista(lista) = pares {
            return Ok(lista.clone());
        }
        let candidatos: Vec<InfoSimbolo> = self
            .info_simbolos()?
            .simbolos
            .into_iter()
            .filter(|i| candidato_auto(i, cotacao))
            .collect();
        let tickers: Vec<Ticker> = self.get("/api/v3/ticker/24hr", &[])?;
        let mut volume: HashMap<String, Decimal> = HashMap::with_capacity(tickers.len());
        for t in tickers {
            // `or 0` do Python: volume ausente conta como zero.
            let v = match t.quote_volume.as_deref() {
                None => Decimal::ZERO,
                Some(s) => s.parse::<Decimal>().map_err(|_| {
                    ErroBinance::RespostaInvalida(format!("quoteVolume de {}: {s:?}", t.symbol))
                })?,
            };
            volume.insert(t.symbol, v);
        }
        let mut com_volume: Vec<(Decimal, InfoSimbolo)> = candidatos
            .into_iter()
            .filter_map(|i| volume.get(&i.nome).map(|v| (*v, i)))
            .collect();
        com_volume.sort_by(|(va, a), (vb, b)| {
            Reverse(va)
                .cmp(&Reverse(vb))
                .then_with(|| a.nome.cmp(&b.nome))
        });
        Ok(com_volume
            .into_iter()
            .take(top_n)
            .map(|(_, i)| i.simbolo)
            .collect())
    }
}
