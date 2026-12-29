use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Serialize;

use crate::ErroDominio;

/// Candle (OHLCV). Preços e volume em `Decimal` (dado exato da corretora). Indicadores pedem
/// `f64` com os métodos `*_f64`, que convertem pelo texto decimal (arredondamento correto, o
/// mesmo double que o Python obtém lendo o CSV).
///
/// Só candles com `fechado == true` podem gerar sinal (SPEC-001).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Candle {
    aberto_em: DateTime<Utc>,
    fechado_em: DateTime<Utc>,
    abertura: Decimal,
    maxima: Decimal,
    minima: Decimal,
    fechamento: Decimal,
    volume: Decimal,
    fechado: bool,
}

/// Conversão com arredondamento correto (o `to_f64` do rust_decimal não garante isso).
pub(crate) fn decimal_para_f64(d: Decimal) -> f64 {
    d.to_string().parse().unwrap_or(f64::NAN)
}

impl Candle {
    #[allow(clippy::too_many_arguments)]
    pub fn novo(
        aberto_em: DateTime<Utc>,
        fechado_em: DateTime<Utc>,
        abertura: Decimal,
        maxima: Decimal,
        minima: Decimal,
        fechamento: Decimal,
        volume: Decimal,
        fechado: bool,
    ) -> Result<Self, ErroDominio> {
        if fechado_em <= aberto_em {
            return Err(ErroDominio::CandleInvalido(
                "fechado_em deve ser posterior a aberto_em",
            ));
        }
        if abertura <= Decimal::ZERO
            || maxima <= Decimal::ZERO
            || minima <= Decimal::ZERO
            || fechamento <= Decimal::ZERO
        {
            return Err(ErroDominio::CandleInvalido("preços devem ser positivos"));
        }
        if volume < Decimal::ZERO {
            return Err(ErroDominio::CandleInvalido("volume negativo"));
        }
        if minima > abertura.min(fechamento) || maxima < abertura.max(fechamento) {
            return Err(ErroDominio::CandleInvalido(
                "mínima/máxima não contêm abertura e fechamento",
            ));
        }
        Ok(Candle {
            aberto_em,
            fechado_em,
            abertura,
            maxima,
            minima,
            fechamento,
            volume,
            fechado,
        })
    }

    pub fn aberto_em(&self) -> DateTime<Utc> {
        self.aberto_em
    }
    pub fn fechado_em(&self) -> DateTime<Utc> {
        self.fechado_em
    }
    pub fn abertura(&self) -> Decimal {
        self.abertura
    }
    pub fn maxima(&self) -> Decimal {
        self.maxima
    }
    pub fn minima(&self) -> Decimal {
        self.minima
    }
    pub fn fechamento(&self) -> Decimal {
        self.fechamento
    }
    pub fn volume(&self) -> Decimal {
        self.volume
    }
    pub fn fechado(&self) -> bool {
        self.fechado
    }

    pub fn abertura_f64(&self) -> f64 {
        decimal_para_f64(self.abertura)
    }
    pub fn maxima_f64(&self) -> f64 {
        decimal_para_f64(self.maxima)
    }
    pub fn minima_f64(&self) -> f64 {
        decimal_para_f64(self.minima)
    }
    pub fn fechamento_f64(&self) -> f64 {
        decimal_para_f64(self.fechamento)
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

    fn t(h: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, h, 0, 0).unwrap()
    }

    fn candle(o: &str, h: &str, l: &str, c: &str) -> Result<Candle, ErroDominio> {
        Candle::novo(t(0), t(1), d(o), d(h), d(l), d(c), d("422.86"), true)
    }

    #[test]
    fn candle_valido() {
        // primeira linha de testdata/paridade/candles.csv
        let k = candle("100.00", "100.61", "99.72", "100.37").unwrap();
        assert_eq!(k.fechamento(), d("100.37"));
        assert!(k.fechado());
        assert_eq!(k.fechado_em() - k.aberto_em(), chrono::Duration::hours(1));
    }

    #[test]
    fn candle_invalido() {
        assert!(
            candle("100", "99", "98", "100").is_err(),
            "máxima abaixo da abertura"
        );
        assert!(
            candle("100", "101", "100.5", "100.7").is_err(),
            "mínima acima da abertura"
        );
        assert!(candle("0", "101", "0", "100").is_err(), "preço zero");
        assert!(
            Candle::novo(t(1), t(1), d("1"), d("1"), d("1"), d("1"), d("0"), true).is_err(),
            "duração zero"
        );
        assert!(
            Candle::novo(t(0), t(1), d("1"), d("1"), d("1"), d("1"), d("-1"), true).is_err(),
            "volume negativo"
        );
    }

    #[test]
    fn conversao_f64_igual_ao_parse_do_texto() {
        // O Python lê o CSV com float(texto); o Rust tem de obter exatamente o mesmo double.
        for s in [
            "100.37",
            "0.1",
            "153.18",
            "97.07",
            "99999.99",
            "0.00000001",
            "123456789.123456789",
        ] {
            assert_eq!(
                decimal_para_f64(d(s)).to_bits(),
                s.parse::<f64>().unwrap().to_bits(),
                "{s}"
            );
        }
    }
}
