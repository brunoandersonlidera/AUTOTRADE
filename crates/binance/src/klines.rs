//! `GET /api/v3/klines` (peso 2; `limit` padrão 500, máximo 1000; conferido em 30/12/2026). No
//! cliente de futuros, `GET /fapi/v1/klines`, com as mesmas linhas (R8.D4, a conferir).
//!
//! Cada linha tem 12 posições; só 0 (abertura, ms), 6 (fechamento, ms) e 8 (negócios) são
//! números, o resto vem em texto. Usamos 0–6. O fechamento é `abertura + intervalo − 1 ms`
//! (pelo exemplo da documentação); conferimos isso para pegar intervalo trocado.

use autotrade_dominio::{Candle, DateTime, Decimal, Simbolo, Utc, config::Timeframe};
use serde_json::Value;

use crate::http::{ClienteBinance, ErroBinance};
use crate::nome_binance;

/// Máximo de linhas por pedido.
pub(crate) const LIMITE_MAXIMO: usize = 1000;

impl ClienteBinance {
    /// Os últimos `limite` candles **fechados** (no máximo 999), em ordem.
    ///
    /// Pede um a mais, porque o último costuma estar em formação, e descarta todo candle cujo
    /// fim (`abertura + intervalo`) ainda não passou no relógio do cliente, como
    /// `remover_candle_aberto` de `robo/dados.py`. Linha fora de ordem, repetida, com campo
    /// inválido ou com fechamento que não bate com o intervalo recusa a resposta inteira.
    pub fn candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        limite: usize,
    ) -> Result<Vec<Candle>, ErroBinance> {
        if limite == 0 {
            return Ok(Vec::new());
        }
        let pedir = (limite + 1).min(LIMITE_MAXIMO);
        let linhas: Vec<Vec<Value>> = self.get(
            self.produto().caminho_klines(),
            &[
                ("symbol", nome_binance(simbolo)),
                ("interval", timeframe.como_str().to_owned()),
                ("limit", pedir.to_string()),
            ],
        )?;
        let agora = self.agora();
        let mut fechados = Vec::with_capacity(linhas.len());
        let mut anterior: Option<DateTime<Utc>> = None;
        for (i, l) in linhas.iter().enumerate() {
            let c = ler_linha(l, timeframe, agora)
                .map_err(|m| ErroBinance::RespostaInvalida(format!("kline {i}: {m}")))?;
            if anterior.is_some_and(|a| c.aberto_em() <= a) {
                return Err(ErroBinance::RespostaInvalida(format!(
                    "kline {i}: fora de ordem ou repetida"
                )));
            }
            anterior = Some(c.aberto_em());
            if c.fechado() {
                fechados.push(c);
            }
        }
        let sobra = fechados.len().saturating_sub(limite);
        fechados.drain(..sobra);
        Ok(fechados)
    }
}

fn ms(v: &Value, campo: &str) -> Result<DateTime<Utc>, String> {
    v.as_i64()
        .and_then(DateTime::from_timestamp_millis)
        .ok_or_else(|| format!("{campo} não é um instante em ms"))
}

fn decimal(v: &Value, campo: &str) -> Result<Decimal, String> {
    v.as_str()
        .and_then(|s| s.parse::<Decimal>().ok())
        .ok_or_else(|| format!("{campo} não é um decimal em texto"))
}

fn ler_linha(l: &[Value], tf: Timeframe, agora: DateTime<Utc>) -> Result<Candle, String> {
    if l.len() < 7 {
        return Err(format!("{} campos, esperado ao menos 7", l.len()));
    }
    let aberto_em = ms(&l[0], "abertura")?;
    let fechado_em = aberto_em + tf.duracao();
    let fim_binance = ms(&l[6], "fechamento")?;
    if fim_binance + chrono::Duration::milliseconds(1) != fechado_em {
        return Err(format!(
            "fechamento {fim_binance} não bate com o intervalo {tf}"
        ));
    }
    Candle::novo(
        aberto_em,
        fechado_em,
        decimal(&l[1], "abertura")?,
        decimal(&l[2], "máxima")?,
        decimal(&l[3], "mínima")?,
        decimal(&l[4], "fechamento")?,
        decimal(&l[5], "volume")?,
        fechado_em <= agora,
    )
    .map_err(|e| e.to_string())
}
