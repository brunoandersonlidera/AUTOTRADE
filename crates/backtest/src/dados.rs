//! Leitura de candles de CSV (igual a `carregar_csv` de `referencia/python/robo/dados.py`).
//!
//! Colunas `ts, open, high, low, close, volume` (procuradas pelo nome; se não houver `ts`, vale
//! a primeira coluna). `ts` é a ABERTURA do candle, em ISO 8601 (sem fuso = UTC) ou em
//! milissegundos desde 1970. Linhas são ordenadas por `ts`. Todo candle de CSV é tratado como
//! fechado; `fechado_em = ts + timeframe`.
//!
//! Diferença intencional em relação ao Python: `ts` repetido é erro (o pandas aceitaria e o
//! backtest usaria os dois candles).

use std::io::Read;
use std::path::Path;
use std::str::FromStr;

use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{Candle, DateTime, Decimal, Utc};
use chrono::NaiveDateTime;

#[derive(Debug, thiserror::Error)]
pub enum ErroCsv {
    #[error("não foi possível ler {caminho}: {erro}")]
    Arquivo { caminho: String, erro: String },
    #[error("CSV inválido: {0}")]
    Formato(String),
    #[error("CSV linha {linha}: {msg}")]
    Linha { linha: usize, msg: String },
}

fn coluna(cab: &csv::StringRecord, nome: &str) -> Result<usize, ErroCsv> {
    cab.iter()
        .position(|h| h.trim() == nome)
        .ok_or_else(|| ErroCsv::Formato(format!("coluna {nome:?} ausente")))
}

fn ler_ts(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        return s
            .parse::<i64>()
            .ok()
            .and_then(DateTime::<Utc>::from_timestamp_millis);
    }
    if let Ok(t) = s.parse::<DateTime<Utc>>() {
        return Some(t);
    }
    [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ]
    .iter()
    .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
    .map(|n| n.and_utc())
}

fn ler_decimal(s: &str) -> Option<Decimal> {
    let s = s.trim();
    Decimal::from_str(s)
        .or_else(|_| Decimal::from_scientific(s))
        .ok()
}

/// Lê candles de qualquer leitor de CSV.
pub fn ler_candles(leitor: impl Read, timeframe: Timeframe) -> Result<Vec<Candle>, ErroCsv> {
    let mut r = csv::Reader::from_reader(leitor);
    let cab = r
        .headers()
        .map_err(|e| ErroCsv::Formato(e.to_string()))?
        .clone();
    let i_ts = coluna(&cab, "ts").unwrap_or(0);
    let cols = [
        coluna(&cab, "open")?,
        coluna(&cab, "high")?,
        coluna(&cab, "low")?,
        coluna(&cab, "close")?,
        coluna(&cab, "volume")?,
    ];
    let mut candles = Vec::new();
    for (n, reg) in r.records().enumerate() {
        let linha = n + 2; // 1 = cabeçalho
        let erro = |msg: String| ErroCsv::Linha { linha, msg };
        let reg = reg.map_err(|e| erro(e.to_string()))?;
        let campo = |i: usize| reg.get(i).unwrap_or("");
        let ts =
            ler_ts(campo(i_ts)).ok_or_else(|| erro(format!("ts inválido: {:?}", campo(i_ts))))?;
        let mut v = [Decimal::ZERO; 5];
        for (dest, &i) in v.iter_mut().zip(&cols) {
            *dest = ler_decimal(campo(i))
                .ok_or_else(|| erro(format!("número inválido: {:?}", campo(i))))?;
        }
        let c = Candle::novo(
            ts,
            ts + timeframe.duracao(),
            v[0],
            v[1],
            v[2],
            v[3],
            v[4],
            true,
        )
        .map_err(|e| erro(e.to_string()))?;
        candles.push((linha, c));
    }
    candles.sort_by_key(|(_, c)| c.aberto_em());
    if let Some(w) = candles
        .windows(2)
        .find(|w| w[0].1.aberto_em() == w[1].1.aberto_em())
    {
        return Err(ErroCsv::Linha {
            linha: w[1].0,
            msg: format!("ts repetido: {}", w[1].1.aberto_em()),
        });
    }
    Ok(candles.into_iter().map(|(_, c)| c).collect())
}

/// Lê candles de um arquivo CSV.
pub fn carregar_csv(caminho: &Path, timeframe: Timeframe) -> Result<Vec<Candle>, ErroCsv> {
    let f = std::fs::File::open(caminho).map_err(|e| ErroCsv::Arquivo {
        caminho: caminho.display().to_string(),
        erro: e.to_string(),
    })?;
    ler_candles(f, timeframe)
}

#[cfg(test)]
mod testes {
    use super::*;

    fn h1() -> Timeframe {
        Timeframe::novo("1h").unwrap()
    }

    fn ler(texto: &str) -> Result<Vec<Candle>, ErroCsv> {
        ler_candles(texto.as_bytes(), h1())
    }

    #[test]
    fn iso_ordenado_e_fechado_em() {
        let c = ler("ts,open,high,low,close,volume\n\
                     2026-01-01T01:00:00Z,2,3,1,2.5,10\n\
                     2026-01-01T00:00:00Z,1,2,0.5,1.5,20\n")
        .unwrap();
        assert_eq!(c.len(), 2);
        let t0: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        assert_eq!(c[0].aberto_em(), t0);
        assert_eq!(c[0].fechado_em(), t0 + h1().duracao());
        assert_eq!(c[0].fechamento(), Decimal::from_str("1.5").unwrap());
        assert!(c.iter().all(Candle::fechado));
    }

    #[test]
    fn milissegundos_sem_fuso_e_colunas_fora_de_ordem() {
        let ms = ler("ts,volume,close,low,high,open\n1767225600000,5,1.5,0.5,2,1\n").unwrap();
        let sem_fuso =
            ler("ts,open,high,low,close,volume\n2026-01-01 00:00:00,1,2,0.5,1.5,5\n").unwrap();
        let com_fuso =
            ler("ts,open,high,low,close,volume\n2026-01-01T00:00:00+00:00,1,2,0.5,1.5,5\n")
                .unwrap();
        assert_eq!(ms, sem_fuso);
        assert_eq!(ms, com_fuso);
    }

    #[test]
    fn primeira_coluna_vale_como_ts() {
        let c =
            ler("data,open,high,low,close,volume\n2026-01-01T00:00:00Z,1,2,0.5,1.5,1e3\n").unwrap();
        assert_eq!(c[0].volume(), Decimal::from(1000));
    }

    #[test]
    fn erros_dizem_a_linha() {
        let e = ler(
            "ts,open,high,low,close,volume\n2026-01-01T00:00:00Z,1,2,0.5,1.5,1\nxx,1,2,0.5,1.5,1\n",
        )
        .unwrap_err();
        assert!(matches!(e, ErroCsv::Linha { linha: 3, .. }), "{e}");
        let e = ler("ts,open,high,low,close,volume\n2026-01-01T00:00:00Z,1,0.9,0.5,1.5,1\n")
            .unwrap_err();
        assert!(
            matches!(e, ErroCsv::Linha { linha: 2, .. }),
            "máxima abaixo do fechamento: {e}"
        );
        let e = ler("ts,open,high,low,close\n").unwrap_err();
        assert!(matches!(e, ErroCsv::Formato(_)), "{e}");
        let e = ler("ts,open,high,low,close,volume\n2026-01-01T00:00:00Z,1,2,0.5,1.5,1\n2026-01-01T00:00:00Z,1,2,0.5,1.5,1\n")
            .unwrap_err();
        assert!(e.to_string().contains("repetido"), "{e}");
        let e = carregar_csv(Path::new("nao/existe.csv"), h1()).unwrap_err();
        assert!(matches!(e, ErroCsv::Arquivo { .. }));
    }
}
