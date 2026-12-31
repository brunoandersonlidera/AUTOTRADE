//! Adaptador REST da Binance: spot e futuros USDⓈ-M.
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
//! R6.D2 (pedidos assinados):
//! - [`assinar`]: HMAC-SHA256 da query; `recvWindow` e `timestamp` pelo relógio do servidor
//!   ([`ClienteBinance::sincronizar_relogio`]);
//! - [`ClienteBinance::criar_ordem`], [`ClienteBinance::consultar_ordem_por_client_id`] e
//!   [`ClienteBinance::cancelar_ordem`], com `newClientOrderId`/`origClientOrderId` da intenção;
//! - erros de envio: 5xx, -1007 e timeout → resultado desconhecido; 429/418 → suspensão até o
//!   fim do `Retry-After`;
//! - endereço por ambiente ([`ClienteBinance::para_ambiente`], seção `[binance]` da config),
//!   demo por padrão.
//!
//! R6.D3 (interface `Exchange`, em `adaptador.rs`):
//! - `criar_ordem` confere status, tipo `MARKET`, filtros desconhecidos, lote
//!   (`LOT_SIZE` ∩ `MARKET_LOT_SIZE`) e nocional pelo `avgPrice` antes de enviar; nada é
//!   arredondado no envio ([`autotrade_exchange::RegrasSimbolo::quantizar_qtd`] é do motor);
//! - ordens abertas, negócios (`myTrades`, com o `clientOrderId` de cada ordem), saldos,
//!   candles e regras do par.
//!
//! Documentação oficial conferida em **30/12/2026** (developers.binance.com, Spot API:
//! market-data-endpoints, general-endpoints, filters, general-api-information,
//! trading-endpoints, account-endpoints, enums, errors e demo-mode; as páginas de filtros,
//! informação geral, erros, enums e demo diziam "Last modified on December 28, 2026").
//!
//! R8.D4 (futuros USDⓈ-M, em `futuros/`): [`ClienteFuturos`], com a interface `Exchange` sobre
//! `/fapi`, pelo endereço `rest_futuros` do ambiente. Caminhos, campos e códigos de futuros
//! **não** foram conferidos pelo dev na documentação (regra da revisão do R7b.D2): ficam a
//! conferir pelo dono ou pelo revisor (lista na entrega R8.D4).
//!
//! Testes só com `wiremock` e respostas sintéticas. Nenhum teste chama a Binance.

mod adaptador;
mod assinatura;
mod futuros;
mod http;
mod info;
mod klines;
mod ordens;
mod pares;
mod tempo;

pub use adaptador::VALIDADE_INFO;
pub use assinatura::assinar;
pub use futuros::{ClienteFuturos, InfoFuturos, VENUE_FUTUROS};
pub use http::{ClienteBinance, ErroBinance};
pub use info::{Catalogo, FiltroLote, FiltroNocional, FiltroPreco, FiltrosSimbolo, InfoSimbolo};
pub use ordens::VENUE;
pub use pares::{BASES_EXCLUIDAS, SUFIXOS_ALAVANCADOS, candidato_auto};

use autotrade_dominio::Simbolo;

/// O nome do par na Binance: `BTC/USDT` → `BTCUSDT`.
pub fn nome_binance(s: &Simbolo) -> String {
    format!("{}{}", s.base(), s.cotacao())
}
