use serde::{Deserialize, Serialize};

use crate::ErroDominio;

/// Sinal da estratégia num candle fechado (na referência Python: 1, -1, 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sinal {
    Compra,
    Venda,
    Nada,
}

impl Sinal {
    pub fn como_inteiro(self) -> i8 {
        match self {
            Sinal::Compra => 1,
            Sinal::Venda => -1,
            Sinal::Nada => 0,
        }
    }
}

impl TryFrom<i8> for Sinal {
    type Error = ErroDominio;
    fn try_from(v: i8) -> Result<Self, Self::Error> {
        match v {
            1 => Ok(Sinal::Compra),
            -1 => Ok(Sinal::Venda),
            0 => Ok(Sinal::Nada),
            _ => Err(ErroDominio::ValorInvalido(format!(
                "sinal deve ser 1, -1 ou 0, veio {v}"
            ))),
        }
    }
}

/// Uma linha de saída da estratégia: o sinal e se o filtro de tendência permite entrar.
/// O filtro só restringe ENTRADAS; a saída no cruzamento contrário continua (SPEC-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaidaSinal {
    pub sinal: Sinal,
    pub permite_long: bool,
    pub permite_short: bool,
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta_inteiro() {
        for s in [Sinal::Compra, Sinal::Venda, Sinal::Nada] {
            assert_eq!(Sinal::try_from(s.como_inteiro()).unwrap(), s);
        }
        assert!(Sinal::try_from(2).is_err());
    }
}
