//! Estratégias de sinal. Sem I/O.
//!
//! Contrato (SPEC-001 e SPEC-005): recebe só candles FECHADOS, devolve um [`SaidaSinal`] por
//! candle, e a saída na posição `i` depende só dos candles `0..=i`. O sinal vale no fechamento do
//! candle e é executado na abertura do seguinte (isso é do backtest e do motor, não daqui).

use autotrade_dominio::config::ConfigEstrategia;
use autotrade_dominio::{Candle, SaidaSinal, Sinal};
use autotrade_indicadores::{ErroIndicador, ema};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroEstrategia {
    #[error("candle {indice} não está fechado: estratégia só aceita candles fechados")]
    CandleAberto { indice: usize },
    #[error("parâmetro inválido: {0}")]
    ParametroInvalido(&'static str),
    #[error(transparent)]
    Indicador(#[from] ErroIndicador),
}

/// Estratégia de sinal sobre candles fechados.
pub trait Estrategia {
    fn sinais(&self, candles: &[Candle]) -> Result<Vec<SaidaSinal>, ErroEstrategia>;
}

/// Linha completa do EMA Cross (sinal + valores das EMAs), para relatório e paridade.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LinhaEmaCross {
    pub ema_rapida: Option<f64>,
    pub ema_lenta: Option<f64>,
    pub ema_tendencia: Option<f64>,
    pub saida: SaidaSinal,
}

/// EMA Cross de `referencia/python/robo/estrategia.py` (SPEC-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmaCross {
    rapida: usize,
    lenta: usize,
    /// Período da EMA de tendência, se o filtro estiver ligado.
    tendencia: Option<usize>,
}

impl EmaCross {
    pub fn nova(
        rapida: usize,
        lenta: usize,
        tendencia: Option<usize>,
    ) -> Result<Self, ErroEstrategia> {
        if rapida == 0 || tendencia == Some(0) {
            return Err(ErroEstrategia::ParametroInvalido(
                "períodos devem ser maiores que zero",
            ));
        }
        if rapida >= lenta {
            return Err(ErroEstrategia::ParametroInvalido(
                "ema_rapida deve ser menor que ema_lenta",
            ));
        }
        Ok(EmaCross {
            rapida,
            lenta,
            tendencia,
        })
    }

    pub fn de_config(c: &ConfigEstrategia) -> Result<Self, ErroEstrategia> {
        let tendencia = c.filtro_tendencia.then_some(c.ema_tendencia as usize);
        EmaCross::nova(c.ema_rapida as usize, c.ema_lenta as usize, tendencia)
    }

    /// Cálculo completo. Mesmas regras do Python:
    /// - `acima = ema_rapida > ema_lenta` (EMA ausente → falso);
    /// - `acima_antes` = `acima` do candle anterior (falso no primeiro);
    /// - válido só se a EMA lenta existe no candle atual E no anterior;
    /// - compra: `acima && !acima_antes && valido`; venda: `!acima && acima_antes && valido`;
    /// - filtro: `permite_long = close > ema_tendencia`, `permite_short = close < ema_tendencia`
    ///   (EMA de tendência ausente → os dois falsos); sem filtro, os dois verdadeiros.
    pub fn calcular(&self, candles: &[Candle]) -> Result<Vec<LinhaEmaCross>, ErroEstrategia> {
        if let Some(indice) = candles.iter().position(|c| !c.fechado()) {
            return Err(ErroEstrategia::CandleAberto { indice });
        }
        let close: Vec<f64> = candles.iter().map(Candle::fechamento_f64).collect();
        let rapida = ema(&close, self.rapida)?;
        let lenta = ema(&close, self.lenta)?;
        let tendencia = match self.tendencia {
            Some(n) => Some(ema(&close, n)?),
            None => None,
        };

        let acima = |i: usize| matches!((rapida[i], lenta[i]), (Some(r), Some(l)) if r > l);
        let mut linhas = Vec::with_capacity(candles.len());
        for i in 0..candles.len() {
            let acima_agora = acima(i);
            let acima_antes = i > 0 && acima(i - 1);
            let valido = lenta[i].is_some() && i > 0 && lenta[i - 1].is_some();
            let sinal = if valido && acima_agora && !acima_antes {
                Sinal::Compra
            } else if valido && !acima_agora && acima_antes {
                Sinal::Venda
            } else {
                Sinal::Nada
            };
            let ema_tendencia = tendencia.as_ref().and_then(|t| t[i]);
            let (permite_long, permite_short) = match (&tendencia, ema_tendencia) {
                (None, _) => (true, true),
                (Some(_), Some(t)) => (close[i] > t, close[i] < t),
                (Some(_), None) => (false, false),
            };
            linhas.push(LinhaEmaCross {
                ema_rapida: rapida[i],
                ema_lenta: lenta[i],
                ema_tendencia,
                saida: SaidaSinal {
                    sinal,
                    permite_long,
                    permite_short,
                },
            });
        }
        Ok(linhas)
    }

    /// Candles a buscar a cada ciclo ao vivo (igual a `candles_minimos` do Python): a EMA precisa
    /// de histórico para convergir ao mesmo valor do gráfico e do backtest.
    pub fn candles_minimos(&self) -> usize {
        let mut n = 250.max(self.lenta * 10);
        if let Some(t) = self.tendencia {
            n = n.max(t * 5);
        }
        n.min(1000)
    }
}

impl Estrategia for EmaCross {
    fn sinais(&self, candles: &[Candle]) -> Result<Vec<SaidaSinal>, ErroEstrategia> {
        Ok(self
            .calcular(candles)?
            .into_iter()
            .map(|l| l.saida)
            .collect())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use autotrade_dominio::{DateTime, Decimal, Utc};
    use proptest::prelude::*;
    use std::path::PathBuf;
    use std::str::FromStr;

    fn paridade(arquivo: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/paridade")
            .join(arquivo)
    }

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    /// candles.csv da referência → candles fechados de 1h.
    fn candles_paridade() -> Vec<Candle> {
        let mut r = csv::Reader::from_path(paridade("candles.csv")).unwrap();
        r.records()
            .map(|l| {
                let l = l.unwrap();
                let ab: DateTime<Utc> = l[0].parse().unwrap();
                Candle::novo(
                    ab,
                    ab + uma_hora(),
                    d(&l[1]),
                    d(&l[2]),
                    d(&l[3]),
                    d(&l[4]),
                    d(&l[5]),
                    true,
                )
                .unwrap()
            })
            .collect()
    }

    fn uma_hora() -> chrono::Duration {
        autotrade_dominio::config::Timeframe::novo("1h")
            .unwrap()
            .duracao()
    }

    struct Esperado {
        ts: String,
        ema_rapida: Option<f64>,
        ema_lenta: Option<f64>,
        ema_tendencia: Option<f64>,
        sinal: i8,
        permite_long: bool,
        permite_short: bool,
    }

    fn esperado(arquivo: &str) -> Vec<Esperado> {
        let mut r = csv::Reader::from_path(paridade(arquivo)).unwrap();
        let cab = r.headers().unwrap().clone();
        let col = |n: &str| cab.iter().position(|h| h == n);
        let (it, ir, il, is, ipl, ips, iten) = (
            col("ts").unwrap(),
            col("ema_rapida").unwrap(),
            col("ema_lenta").unwrap(),
            col("sinal").unwrap(),
            col("permite_long").unwrap(),
            col("permite_short").unwrap(),
            col("ema_tendencia"),
        );
        let num = |s: &str| (!s.is_empty()).then(|| s.parse::<f64>().unwrap());
        let boo = |s: &str| match s {
            "true" => true,
            "false" => false,
            _ => panic!("booleano inválido {s}"),
        };
        r.records()
            .map(|l| {
                let l = l.unwrap();
                Esperado {
                    ts: l[it].to_owned(),
                    ema_rapida: num(&l[ir]),
                    ema_lenta: num(&l[il]),
                    ema_tendencia: iten.and_then(|i| num(&l[i])),
                    sinal: l[is].parse().unwrap(),
                    permite_long: boo(&l[ipl]),
                    permite_short: boo(&l[ips]),
                }
            })
            .collect()
    }

    fn conferir_paridade(arquivo: &str, estrategia: &EmaCross) {
        let candles = candles_paridade();
        let obtido = estrategia.calcular(&candles).unwrap();
        let esperado = esperado(arquivo);
        assert_eq!(obtido.len(), esperado.len());
        let ema_ok = |a: Option<f64>, b: Option<f64>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => (a - b).abs() < 1e-9,
            _ => false,
        };
        for (i, (o, e)) in obtido.iter().zip(&esperado).enumerate() {
            assert_eq!(
                candles[i]
                    .aberto_em()
                    .format("%Y-%m-%dT%H:%M:%SZ")
                    .to_string(),
                e.ts
            );
            assert!(
                ema_ok(o.ema_rapida, e.ema_rapida),
                "{arquivo} linha {i} ema_rapida"
            );
            assert!(
                ema_ok(o.ema_lenta, e.ema_lenta),
                "{arquivo} linha {i} ema_lenta"
            );
            assert!(
                ema_ok(o.ema_tendencia, e.ema_tendencia),
                "{arquivo} linha {i} ema_tendencia"
            );
            assert_eq!(
                o.saida.sinal.como_inteiro(),
                e.sinal,
                "{arquivo} linha {i} ({}) sinal",
                e.ts
            );
            assert_eq!(
                o.saida.permite_long, e.permite_long,
                "{arquivo} linha {i} permite_long"
            );
            assert_eq!(
                o.saida.permite_short, e.permite_short,
                "{arquivo} linha {i} permite_short"
            );
        }
    }

    #[test]
    fn paridade_ema_9_21_sem_filtro() {
        conferir_paridade("sinais_ema_9_21.csv", &EmaCross::nova(9, 21, None).unwrap());
    }

    #[test]
    fn paridade_ema_9_21_com_filtro_200() {
        conferir_paridade(
            "sinais_ema_9_21_filtro200.csv",
            &EmaCross::nova(9, 21, Some(200)).unwrap(),
        );
    }

    #[test]
    fn sem_ema_de_tendencia_nenhuma_entrada_e_permitida() {
        // revisão R0.D3: enquanto a EMA 200 aquece, permite_long e permite_short são falsos
        let linhas = EmaCross::nova(9, 21, Some(200))
            .unwrap()
            .calcular(&candles_paridade())
            .unwrap();
        for l in &linhas[..199] {
            assert!(l.ema_tendencia.is_none());
            assert!(!l.saida.permite_long && !l.saida.permite_short);
        }
        assert!(linhas[199].ema_tendencia.is_some());
    }

    #[test]
    fn sinais_alternam_e_cobrem_os_dados() {
        let s = EmaCross::nova(9, 21, None)
            .unwrap()
            .sinais(&candles_paridade())
            .unwrap();
        let nao_nulos: Vec<_> = s
            .iter()
            .map(|x| x.sinal)
            .filter(|x| *x != Sinal::Nada)
            .collect();
        assert_eq!(
            nao_nulos.len(),
            36,
            "18 compras + 18 vendas (README da paridade)"
        );
        assert!(
            nao_nulos.windows(2).all(|w| w[0] != w[1]),
            "SPEC-001 R4: sinais alternam"
        );
    }

    #[test]
    fn sem_sinal_antes_da_ema_lenta_existir() {
        let linhas = EmaCross::nova(9, 21, None)
            .unwrap()
            .calcular(&candles_paridade())
            .unwrap();
        // a EMA lenta existe a partir do índice 20; sinal exige ela no atual e no anterior
        assert!(linhas[..21].iter().all(|l| l.saida.sinal == Sinal::Nada));
    }

    #[test]
    fn candle_aberto_e_recusado() {
        let mut c = candles_paridade()[..30].to_vec();
        let u = c.pop().unwrap();
        let aberto = Candle::novo(
            u.aberto_em(),
            u.fechado_em(),
            u.abertura(),
            u.maxima(),
            u.minima(),
            u.fechamento(),
            u.volume(),
            false,
        )
        .unwrap();
        c.push(aberto);
        assert_eq!(
            EmaCross::nova(9, 21, None).unwrap().sinais(&c),
            Err(ErroEstrategia::CandleAberto { indice: 29 })
        );
    }

    #[test]
    fn parametros_invalidos() {
        assert!(EmaCross::nova(21, 21, None).is_err());
        assert!(EmaCross::nova(30, 21, None).is_err());
        assert!(EmaCross::nova(0, 21, None).is_err());
        assert!(EmaCross::nova(9, 21, Some(0)).is_err());
        let cfg = autotrade_dominio::Config::default();
        assert_eq!(
            EmaCross::de_config(&cfg.estrategia).unwrap(),
            EmaCross::nova(9, 21, None).unwrap()
        );
    }

    #[test]
    fn candles_minimos_igual_ao_python() {
        // max(250, lenta*10), com filtro max(n, tendencia*5), limitado a 1000
        assert_eq!(EmaCross::nova(9, 21, None).unwrap().candles_minimos(), 250);
        assert_eq!(
            EmaCross::nova(9, 21, Some(200)).unwrap().candles_minimos(),
            1000
        );
        assert_eq!(EmaCross::nova(20, 50, None).unwrap().candles_minimos(), 500);
        assert_eq!(
            EmaCross::nova(20, 150, None).unwrap().candles_minimos(),
            1000
        );
    }

    #[test]
    fn serie_vazia() {
        assert_eq!(
            EmaCross::nova(9, 21, Some(200))
                .unwrap()
                .sinais(&[])
                .unwrap(),
            vec![]
        );
    }

    // ---- empate exato (revisão R2.D2) ----
    // Os dados de paridade nunca têm empate; aqui a série constante faz as EMAs ficarem
    // exatamente iguais ao fechamento (graças ao "pular quando igual" da R2.D1). No Python, empate
    // conta como "não acima" (`>` estrito) e não permite entrada no filtro (close == EMA). Os
    // valores esperados foram conferidos rodando `calcular_sinais` da referência nestas séries.

    /// Candles fechados de 1h com abertura = máxima = mínima = fechamento.
    fn candles_de_fechamentos(fechamentos: &[f64]) -> Vec<Candle> {
        let inicio: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
        fechamentos
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let ab = inicio + uma_hora() * i as i32;
                let p = d(&format!("{f:.2}"));
                Candle::novo(ab, ab + uma_hora(), p, p, p, p, d("1"), true).unwrap()
            })
            .collect()
    }

    fn com_cauda(cauda: &[f64]) -> Vec<f64> {
        let mut v = vec![100.0; 300];
        v.extend_from_slice(cauda);
        v
    }

    #[test]
    fn empate_serie_constante_sem_sinal() {
        let linhas = EmaCross::nova(9, 21, None)
            .unwrap()
            .calcular(&candles_de_fechamentos(&[100.0; 300]))
            .unwrap();
        // pré-condição: empate EXATO em todos os candles com as duas EMAs
        for l in &linhas[20..] {
            assert_eq!((l.ema_rapida, l.ema_lenta), (Some(100.0), Some(100.0)));
        }
        assert!(linhas.iter().all(|l| l.saida.sinal == Sinal::Nada));
    }

    #[test]
    fn empate_conta_como_nao_acima() {
        let e = EmaCross::nova(9, 21, None).unwrap();
        // constante e depois queda: empate já era "não acima", então cair não é cruzamento
        let queda = e
            .sinais(&candles_de_fechamentos(&com_cauda(&[
                99.0, 98.0, 97.0, 96.0, 95.0,
            ])))
            .unwrap();
        assert!(
            queda.iter().all(|s| s.sinal == Sinal::Nada),
            "queda depois do empate não gera venda"
        );
        // constante e depois alta: sai de "não acima" para "acima" → uma compra, no 1º candle de alta
        let alta = e
            .sinais(&candles_de_fechamentos(&com_cauda(&[
                101.0, 102.0, 103.0, 104.0, 105.0,
            ])))
            .unwrap();
        let sinais: Vec<_> = alta
            .iter()
            .enumerate()
            .filter(|(_, s)| s.sinal != Sinal::Nada)
            .map(|(i, s)| (i, s.sinal))
            .collect();
        assert_eq!(sinais, vec![(300, Sinal::Compra)]);
    }

    #[test]
    fn empate_com_filtro_nao_permite_entrada() {
        let linhas = EmaCross::nova(9, 21, Some(200))
            .unwrap()
            .calcular(&candles_de_fechamentos(&[100.0; 300]))
            .unwrap();
        for l in &linhas[199..] {
            assert_eq!(
                l.ema_tendencia,
                Some(100.0),
                "pré-condição: close == EMA 200 exatamente"
            );
            assert!(
                !l.saida.permite_long,
                "close == EMA de tendência não permite long"
            );
            assert!(
                !l.saida.permite_short,
                "close == EMA de tendência não permite short"
            );
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        // SPEC-001 R3: alterar o último candle não altera nenhum sinal anterior.
        #[test]
        fn alterar_ultimo_candle_nao_muda_sinais_anteriores(fim in 30usize..1200, fator in 0.5f64..1.5, filtro in any::<bool>()) {
            let base = candles_paridade();
            let original = base[..fim].to_vec();
            let mut alterada = original.clone();
            let u = alterada.pop().unwrap();
            let novo_close = Decimal::from_str(&format!("{:.2}", u.fechamento_f64() * fator)).unwrap().max(d("0.01"));
            let alto = u.maxima().max(novo_close).max(u.abertura());
            let baixo = u.minima().min(novo_close).min(u.abertura());
            alterada.push(Candle::novo(u.aberto_em(), u.fechado_em(), u.abertura(), alto, baixo, novo_close, u.volume(), true).unwrap());
            let e = EmaCross::nova(9, 21, filtro.then_some(200)).unwrap();
            let a = e.sinais(&original).unwrap();
            let b = e.sinais(&alterada).unwrap();
            prop_assert_eq!(&a[..fim - 1], &b[..fim - 1]);
        }
    }
}
