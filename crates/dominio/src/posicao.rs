use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::{ErroDominio, Lado, Simbolo};

/// Posição aberta pelo robô (equivalente a `Posicao` de `referencia/python/robo/corretoras.py`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Posicao {
    simbolo: Simbolo,
    lado: Lado,
    qtd: Decimal,
    entrada: Decimal,
    stop: Decimal,
    alvo: Option<Decimal>,
    aberta_em: DateTime<Utc>,
}

impl Posicao {
    /// Valida: quantidade e entrada positivas; stop do lado da perda e alvo do lado do ganho.
    pub fn nova(
        simbolo: Simbolo,
        lado: Lado,
        qtd: Decimal,
        entrada: Decimal,
        stop: Decimal,
        alvo: Option<Decimal>,
        aberta_em: DateTime<Utc>,
    ) -> Result<Self, ErroDominio> {
        if qtd <= Decimal::ZERO {
            return Err(ErroDominio::PosicaoInvalida("quantidade deve ser positiva"));
        }
        if entrada <= Decimal::ZERO || stop <= Decimal::ZERO {
            return Err(ErroDominio::PosicaoInvalida(
                "entrada e stop devem ser positivos",
            ));
        }
        let stop_ok = match lado {
            Lado::Comprado => stop < entrada,
            Lado::Vendido => stop > entrada,
        };
        if !stop_ok {
            return Err(ErroDominio::PosicaoInvalida(
                "stop do lado errado da entrada",
            ));
        }
        if let Some(a) = alvo {
            let alvo_ok = match lado {
                Lado::Comprado => a > entrada,
                Lado::Vendido => a < entrada && a > Decimal::ZERO,
            };
            if !alvo_ok {
                return Err(ErroDominio::PosicaoInvalida(
                    "alvo do lado errado da entrada",
                ));
            }
        }
        Ok(Posicao {
            simbolo,
            lado,
            qtd,
            entrada,
            stop,
            alvo,
            aberta_em,
        })
    }

    pub fn simbolo(&self) -> &Simbolo {
        &self.simbolo
    }
    pub fn lado(&self) -> Lado {
        self.lado
    }
    pub fn qtd(&self) -> Decimal {
        self.qtd
    }
    pub fn entrada(&self) -> Decimal {
        self.entrada
    }
    pub fn stop(&self) -> Decimal {
        self.stop
    }
    pub fn alvo(&self) -> Option<Decimal> {
        self.alvo
    }
    pub fn aberta_em(&self) -> DateTime<Utc> {
        self.aberta_em
    }

    /// Resultado bruto (sem taxas) se fechada a `preco`: lado × qtd × (preço − entrada).
    pub fn resultado_bruto(&self, preco: Decimal) -> Decimal {
        Decimal::from(self.lado.sinal()) * self.qtd * (preco - self.entrada)
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use chrono::TimeZone;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn pos(lado: Lado, stop: &str, alvo: Option<&str>) -> Result<Posicao, ErroDominio> {
        Posicao::nova(
            "BTC/USDT".parse().unwrap(),
            lado,
            d("0.5"),
            d("100"),
            d(stop),
            alvo.map(d),
            Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        )
    }

    #[test]
    fn comprada_e_vendida_validas() {
        let c = pos(Lado::Comprado, "97", Some("106")).unwrap();
        assert_eq!(c.resultado_bruto(d("110")), d("5.0"));
        let v = pos(Lado::Vendido, "103", Some("94")).unwrap();
        assert_eq!(v.resultado_bruto(d("110")), d("-5.0"));
        assert!(pos(Lado::Comprado, "97", None).is_ok());
    }

    #[test]
    fn stop_ou_alvo_do_lado_errado() {
        assert!(pos(Lado::Comprado, "103", None).is_err());
        assert!(pos(Lado::Vendido, "97", None).is_err());
        assert!(pos(Lado::Comprado, "97", Some("95")).is_err());
        assert!(pos(Lado::Vendido, "103", Some("105")).is_err());
        assert!(
            pos(Lado::Comprado, "100", None).is_err(),
            "stop igual à entrada"
        );
    }

    #[test]
    fn quantidade_nao_positiva() {
        let r = Posicao::nova(
            "BTC/USDT".parse().unwrap(),
            Lado::Comprado,
            Decimal::ZERO,
            d("100"),
            d("97"),
            None,
            Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        );
        assert!(r.is_err());
    }
}
