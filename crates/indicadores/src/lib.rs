//! Indicadores técnicos, em lote e incrementais. Sem I/O.
//!
//! Valores em `f64` (análise, não contabilidade; a conversão para `Decimal` acontece no risco).
//! Valor ausente (indicador ainda aquecendo) é `None`.
//!
//! Regra de causalidade: o valor na posição `i` depende só das entradas `0..=i`.

use std::collections::VecDeque;

/// Erros de parâmetro.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroIndicador {
    #[error("período deve ser maior que zero")]
    PeriodoZero,
}

/// Média móvel exponencial igual a `serie.ewm(span=n, adjust=False, min_periods=n).mean()` do
/// pandas (referência Python, `robo/indicadores.py`):
///
/// - `alpha = 2/(n+1)`;
/// - semente no primeiro valor; depois `w = (1-alpha)·w + alpha·x`;
/// - como o pandas, **não** atualiza quando `w == x` (`(1-alpha)·w + alpha·w` pode arredondar
///   para longe de `w`; o pandas pula esse caso para série constante ficar constante);
/// - ausente antes de `n` valores.
///
/// O pandas calcula `alpha = 1/(1+(n-1)/2)` e divide por `(1-alpha)+alpha`; os testes conferem que
/// isso dá exatamente `2/(n+1)` e 1,0 para n de 1 a 1000, então a forma simples é bit a bit igual.
///
/// Entradas não finitas não são esperadas (candles validados); NaN propagaria.
#[derive(Debug, Clone)]
pub struct Ema {
    periodo: usize,
    alpha: f64,
    fator_antigo: f64,
    valor: Option<f64>,
    contagem: usize,
}

fn alpha(periodo: usize) -> f64 {
    2.0 / (periodo as f64 + 1.0)
}

impl Ema {
    pub fn nova(periodo: usize) -> Result<Self, ErroIndicador> {
        if periodo == 0 {
            return Err(ErroIndicador::PeriodoZero);
        }
        let alpha = alpha(periodo);
        Ok(Ema {
            periodo,
            alpha,
            fator_antigo: 1.0 - alpha,
            valor: None,
            contagem: 0,
        })
    }

    pub fn periodo(&self) -> usize {
        self.periodo
    }

    /// Acrescenta um valor e devolve a EMA (ou `None` enquanto aquece).
    pub fn atualizar(&mut self, x: f64) -> Option<f64> {
        self.contagem += 1;
        let w = match self.valor {
            None => x,
            Some(w) if w != x => self.fator_antigo * w + self.alpha * x,
            Some(w) => w,
        };
        self.valor = Some(w);
        self.atual()
    }

    /// EMA atual, sem acrescentar valor.
    pub fn atual(&self) -> Option<f64> {
        if self.contagem >= self.periodo {
            self.valor
        } else {
            None
        }
    }
}

/// EMA de uma série inteira (mesmo cálculo de [`Ema`], escrito como laço próprio).
pub fn ema(serie: &[f64], periodo: usize) -> Result<Vec<Option<f64>>, ErroIndicador> {
    if periodo == 0 {
        return Err(ErroIndicador::PeriodoZero);
    }
    let alpha = alpha(periodo);
    let fator = 1.0 - alpha;
    let mut saida = Vec::with_capacity(serie.len());
    let mut w = f64::NAN;
    for (i, &x) in serie.iter().enumerate() {
        if i == 0 {
            w = x;
        } else if w != x {
            w = fator * w + alpha * x;
        }
        saida.push(if i + 1 >= periodo { Some(w) } else { None });
    }
    Ok(saida)
}

/// Média móvel simples (soma da janela na ordem de chegada, dividida pelo período).
/// Ausente antes de `n` valores.
#[derive(Debug, Clone)]
pub struct Sma {
    periodo: usize,
    janela: VecDeque<f64>,
}

impl Sma {
    pub fn nova(periodo: usize) -> Result<Self, ErroIndicador> {
        if periodo == 0 {
            return Err(ErroIndicador::PeriodoZero);
        }
        Ok(Sma {
            periodo,
            janela: VecDeque::with_capacity(periodo),
        })
    }

    pub fn periodo(&self) -> usize {
        self.periodo
    }

    pub fn atualizar(&mut self, x: f64) -> Option<f64> {
        if self.janela.len() == self.periodo {
            self.janela.pop_front();
        }
        self.janela.push_back(x);
        self.atual()
    }

    pub fn atual(&self) -> Option<f64> {
        (self.janela.len() == self.periodo)
            .then(|| self.janela.iter().sum::<f64>() / self.periodo as f64)
    }
}

/// SMA de uma série inteira.
pub fn sma(serie: &[f64], periodo: usize) -> Result<Vec<Option<f64>>, ErroIndicador> {
    if periodo == 0 {
        return Err(ErroIndicador::PeriodoZero);
    }
    Ok((0..serie.len())
        .map(|i| {
            (i + 1 >= periodo)
                .then(|| serie[i + 1 - periodo..=i].iter().sum::<f64>() / periodo as f64)
        })
        .collect())
}

#[cfg(test)]
mod testes {
    use super::*;
    use proptest::prelude::*;
    use std::path::PathBuf;

    fn bits(v: &[Option<f64>]) -> Vec<Option<u64>> {
        v.iter().map(|x| x.map(f64::to_bits)).collect()
    }

    #[test]
    fn periodo_zero_e_erro() {
        assert_eq!(ema(&[1.0], 0), Err(ErroIndicador::PeriodoZero));
        assert_eq!(sma(&[1.0], 0), Err(ErroIndicador::PeriodoZero));
        assert!(Ema::nova(0).is_err());
        assert!(Sma::nova(0).is_err());
    }

    #[test]
    fn sma_da_skill_e_causalidade() {
        // skill /lidera-trade-indicadores: SMA(3) de 1,2,3,4 → ausente, ausente, 2, 3
        assert_eq!(
            sma(&[1.0, 2.0, 3.0, 4.0], 3).unwrap(),
            vec![None, None, Some(2.0), Some(3.0)]
        );
        // mudar o 4º não muda o 3º
        let mudada = sma(&[1.0, 2.0, 3.0, 400.0], 3).unwrap();
        assert_eq!(mudada[2], Some(2.0));
        assert_eq!(mudada[3], Some(135.0));
    }

    #[test]
    fn ema_calculada_a_mao() {
        // EMA(3): alpha = 0,5. 1 → 1,5 → 2,25 → 3,125; ausente nas duas primeiras.
        assert_eq!(
            ema(&[1.0, 2.0, 3.0, 4.0], 3).unwrap(),
            vec![None, None, Some(2.25), Some(3.125)]
        );
        // mudar o 4º não muda o 3º
        assert_eq!(ema(&[1.0, 2.0, 3.0, 400.0], 3).unwrap()[2], Some(2.25));
        // EMA(1) é a própria série
        assert_eq!(
            ema(&[5.0, 7.0, 6.0], 1).unwrap(),
            vec![Some(5.0), Some(7.0), Some(6.0)]
        );
        // série constante fica exatamente constante
        assert!(
            ema(&[0.1; 50], 21).unwrap()[20..]
                .iter()
                .all(|v| *v == Some(0.1))
        );
        assert_eq!(ema(&[], 3).unwrap(), vec![]);
    }

    #[test]
    fn forma_simples_e_bit_a_bit_a_do_pandas() {
        // O pandas usa alpha = 1/(1+(n-1)/2) e divide por (1-alpha)+alpha. Para n de 1 a 1000 os
        // dois dão exatamente 2/(n+1) e 1,0; por isso a fórmula simples é idêntica.
        for n in 1..=1000usize {
            let a_pandas = 1.0 / (1.0 + (n as f64 - 1.0) / 2.0);
            assert_eq!(alpha(n).to_bits(), a_pandas.to_bits(), "alpha n={n}");
            assert_eq!((1.0 - a_pandas) + a_pandas, 1.0, "denominador n={n}");
        }
    }

    #[test]
    fn pular_quando_igual_mantem_serie_constante() {
        // Acha casos em que (1-alpha)·x + alpha·x != x; sem o "pular quando igual" do pandas a
        // EMA de uma série constante sairia do valor.
        let mut casos = 0;
        for n in 2..200usize {
            for x in [0.1, 0.3, 0.7, 1.1, 97.07, 100.37, 153.18, 12345.678] {
                let a = alpha(n);
                if (1.0 - a) * x + a * x != x {
                    casos += 1;
                    let v = ema(&vec![x; n + 5], n).unwrap();
                    assert!(v[n - 1..].iter().all(|y| *y == Some(x)), "n={n} x={x}");
                }
            }
        }
        assert!(
            casos > 0,
            "nenhum caso de arredondamento encontrado: o teste não prova nada"
        );
    }

    /// Lê uma coluna do CSV de sinais da referência (campo vazio = ausente).
    fn coluna(arquivo: &str, nome: &str) -> Vec<Option<f64>> {
        let caminho = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/paridade")
            .join(arquivo);
        let mut r = csv::Reader::from_path(caminho).unwrap();
        let idx = r.headers().unwrap().iter().position(|h| h == nome).unwrap();
        r.records()
            .map(|l| {
                let l = l.unwrap();
                let s = &l[idx];
                (!s.is_empty()).then(|| s.parse().unwrap())
            })
            .collect()
    }

    #[test]
    fn ema_identica_a_referencia_python_bit_a_bit() {
        let fechamentos: Vec<f64> = coluna("../paridade/candles.csv", "close")
            .into_iter()
            .map(Option::unwrap)
            .collect();
        assert_eq!(fechamentos.len(), 1200);
        for (arquivo, coluna_ema, n) in [
            ("sinais_ema_9_21.csv", "ema_rapida", 9),
            ("sinais_ema_9_21.csv", "ema_lenta", 21),
            ("sinais_ema_9_21_filtro200.csv", "ema_tendencia", 200),
        ] {
            let esperado = coluna(arquivo, coluna_ema);
            let obtido = ema(&fechamentos, n).unwrap();
            // critério da SPEC-005: erro absoluto < 1e-9 e mesma posição de ausência
            let mut maior = 0.0_f64;
            for (i, (e, o)) in esperado.iter().zip(&obtido).enumerate() {
                assert_eq!(
                    e.is_some(),
                    o.is_some(),
                    "{coluna_ema} ausência diferente em {i}"
                );
                if let (Some(e), Some(o)) = (e, o) {
                    maior = maior.max((e - o).abs());
                }
            }
            assert!(maior < 1e-9, "{coluna_ema}: erro {maior}");
            // e, mais forte, idêntica bit a bit (o CSV grava repr(), que volta ao mesmo double)
            assert_eq!(
                bits(&obtido),
                bits(&esperado),
                "EMA {n} não é bit a bit igual ao pandas"
            );
        }
    }

    proptest! {
        #[test]
        fn ema_lote_igual_incremental(serie in prop::collection::vec(1.0e-3f64..1.0e6, 0..300), n in 1usize..60) {
            let lote = ema(&serie, n).unwrap();
            let mut inc = Ema::nova(n).unwrap();
            let incremental: Vec<_> = serie.iter().map(|&x| inc.atualizar(x)).collect();
            prop_assert_eq!(bits(&lote), bits(&incremental));
            prop_assert_eq!(inc.atual().map(f64::to_bits), lote.last().copied().flatten().map(f64::to_bits));
        }

        #[test]
        fn sma_lote_igual_incremental(serie in prop::collection::vec(-1.0e6f64..1.0e6, 0..300), n in 1usize..60) {
            let lote = sma(&serie, n).unwrap();
            let mut inc = Sma::nova(n).unwrap();
            let incremental: Vec<_> = serie.iter().map(|&x| inc.atualizar(x)).collect();
            prop_assert_eq!(bits(&lote), bits(&incremental));
        }

        #[test]
        fn futuro_nao_muda_passado(serie in prop::collection::vec(1.0f64..1.0e4, 2..200), n in 1usize..40, novo in 1.0f64..1.0e4) {
            let mut alterada = serie.clone();
            let ultimo = alterada.len() - 1;
            alterada[ultimo] = novo;
            for f in [ema, sma] {
                let a = f(&serie, n).unwrap();
                let b = f(&alterada, n).unwrap();
                prop_assert_eq!(bits(&a[..ultimo]), bits(&b[..ultimo]));
            }
        }
    }
}
