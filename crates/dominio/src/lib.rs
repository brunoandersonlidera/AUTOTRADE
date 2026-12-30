//! Tipos, estados e transições do domínio do Lidera Auto Trade.
//!
//! Sem I/O. Dinheiro, preço e quantidade de ordens em [`rust_decimal::Decimal`].
//! Estados de ordem e transições permitidas: SPEC-003.

mod candle;
pub mod config;
mod credenciais;
mod erro;
mod fill;
mod mercado;
mod ordem;
mod posicao;
mod sinal;

pub use candle::Candle;
pub use config::Config;
pub use credenciais::{Credenciais, Segredo};
pub use erro::ErroDominio;
pub use fill::{Fill, Funding};
pub use mercado::{Ambiente, Lado, LadoOrdem, Mercado, Simbolo};
pub use ordem::{
    ClientOrderId, DecisionId, EstadoOrdem, Intencao, NovaIntencao, TipoOrdem, Transicao,
};
pub use posicao::Posicao;
pub use sinal::{SaidaSinal, Sinal};

pub use chrono::{DateTime, Utc};
pub use rust_decimal::Decimal;
