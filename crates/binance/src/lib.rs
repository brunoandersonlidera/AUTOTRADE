//! Adaptador REST da Binance (spot; futuros na R8).
//!
//! Só este crate conhece HTTP (SPEC-005). A interface `Exchange` é síncrona: o cliente usa o
//! `reqwest` bloqueante, que roda o próprio `tokio` por dentro.
//!
//! R6.D1 (dados públicos, sem chave):
//! - [`ClienteBinance::candles`]: `GET /api/v3/klines`, só candles fechados;
//! - [`ClienteBinance::info_simbolos`] e [`ClienteBinance::info_simbolo`]:
//!   `GET /api/v3/exchangeInfo`, com os filtros do símbolo ([`FiltrosSimbolo`]);
//! - [`ClienteBinance::selecionar_pares`]: a seleção `auto` de `robo/dados.py`, por
//!   `GET /api/v3/ticker/24hr`.
//!
//! Documentação oficial conferida em **30/12/2026** (developers.binance.com, Spot API:
//! market-data-endpoints, general-endpoints, filters e general-api-information; as páginas de
//! filtros e de informação geral diziam "Last modified on December 28, 2026").
//!
//! Testes só com `wiremock` e respostas sintéticas. Nenhum teste chama a Binance.

mod http;
mod info;
mod klines;
mod pares;

pub use http::{ClienteBinance, ErroBinance};
pub use info::{Catalogo, FiltroLote, FiltroNocional, FiltroPreco, FiltrosSimbolo, InfoSimbolo};
pub use pares::{BASES_EXCLUIDAS, SUFIXOS_ALAVANCADOS, candidato_auto};

use autotrade_dominio::Simbolo;

/// O nome do par na Binance: `BTC/USDT` → `BTCUSDT`.
pub fn nome_binance(s: &Simbolo) -> String {
    format!("{}{}", s.base(), s.cotacao())
}
