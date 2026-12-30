//! Backtest candle a candle e métricas. Sem I/O. Dinheiro, preço e quantidade em [`Decimal`].
//!
//! Regras de `referencia/python/robo/backtest.py` (as mesmas do robô ao vivo):
//! - o sinal é lido no fechamento do candle e executado na ABERTURA do seguinte;
//! - stop e alvo são checados dentro de cada candle pela máxima e mínima; se os dois forem
//!   tocados no mesmo candle, vale o stop (conservador);
//! - stop e alvo com gap executam no pior/melhor entre a abertura e o nível: no comprado,
//!   stop em `min(abertura, stop)` e alvo em `max(abertura, alvo)`; no vendido, o espelho;
//! - spot só opera comprado; futuros operam comprado e vendido e viram a mão no cruzamento;
//! - taxa e slippage são cobrados na entrada e na saída.
//!
//! Limitações (iguais às do Python): não há funding nem liquidação em futuros.

mod dados;

use std::fmt;

use autotrade_dominio::config::{Config, ConfigRisco};
use autotrade_dominio::{Candle, DateTime, Decimal, Lado, Mercado, SaidaSinal, Sinal, Utc};
use autotrade_estrategia::{ErroEstrategia, Estrategia};
use autotrade_risco::{precos_saida, tamanho_posicao};

pub use dados::{ErroCsv, carregar_csv, ler_candles};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroBacktest {
    #[error("{sinais} sinais para {candles} candles: as quantidades devem ser iguais")]
    TamanhosDiferentes { candles: usize, sinais: usize },
    #[error("candle {indice} não é posterior ao anterior (candles fora de ordem ou repetidos)")]
    ForaDeOrdem { indice: usize },
    #[error(transparent)]
    Estrategia(#[from] ErroEstrategia),
}

/// Parâmetros do backtest. Percentuais como no config (`0.10` = 0,10 %).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parametros {
    pub mercado: Mercado,
    pub risco: ConfigRisco,
    /// 1 no spot; `futuros.alavancagem` em futuros.
    pub alavancagem: Decimal,
    /// Taxa por lado, em % do valor negociado.
    pub taxa_pct: Decimal,
    /// Slippage por lado, em % do preço.
    pub slippage_pct: Decimal,
    pub capital_inicial: Decimal,
}

impl Parametros {
    /// Mesmo mapeamento de `taxa()` e `alavancagem()` de `robo/config.py`.
    pub fn de_config(cfg: &Config) -> Self {
        let futuros = cfg.mercado == Mercado::Futuros;
        Parametros {
            mercado: cfg.mercado,
            risco: cfg.risco.clone(),
            alavancagem: if futuros {
                Decimal::from(cfg.futuros.alavancagem)
            } else {
                Decimal::ONE
            },
            taxa_pct: if futuros {
                cfg.custos.taxa_futuros_pct
            } else {
                cfg.custos.taxa_spot_pct
            },
            slippage_pct: cfg.custos.slippage_pct,
            capital_inicial: cfg.backtest.capital_inicial,
        }
    }
}

/// Por que a operação foi encerrada (mesmo texto do Python).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MotivoSaida {
    Cruzamento,
    Stop,
    Alvo,
    FimDoTeste,
}

impl MotivoSaida {
    pub fn como_str(self) -> &'static str {
        match self {
            MotivoSaida::Cruzamento => "cruzamento",
            MotivoSaida::Stop => "stop",
            MotivoSaida::Alvo => "alvo",
            MotivoSaida::FimDoTeste => "fim do teste",
        }
    }
}

impl fmt::Display for MotivoSaida {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.como_str())
    }
}

/// Operação encerrada. Preços já com slippage; `resultado` líquido das duas taxas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operacao {
    pub lado: Lado,
    /// Abertura do candle em que a entrada foi executada.
    pub entrada_em: DateTime<Utc>,
    pub entrada: Decimal,
    pub qtd: Decimal,
    pub saida_em: DateTime<Utc>,
    pub saida: Decimal,
    pub motivo: MotivoSaida,
    pub resultado: Decimal,
}

/// Métricas de um backtest. Percentuais em pontos (`-3.22` = −3,22 %).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resumo {
    pub par: String,
    pub retorno_pct: Decimal,
    pub buy_hold_pct: Decimal,
    pub operacoes: usize,
    pub acerto_pct: Decimal,
    /// Soma dos ganhos / soma das perdas; ausente se não houve perda.
    pub fator_lucro: Option<Decimal>,
    /// Maior queda da curva de capital em relação ao pico anterior (≤ 0).
    pub drawdown_max_pct: Decimal,
    pub taxas: Decimal,
}

impl Resumo {
    /// Arredondado como no relatório do Python (`Resultado.resumo()`): 2 casas, acerto com 1.
    /// Empate vai para o par (como o `round` do Python), e zeros à direita são removidos.
    pub fn arredondado(&self) -> Resumo {
        let r = |x: Decimal, casas: u32| x.round_dp(casas).normalize();
        Resumo {
            par: self.par.clone(),
            retorno_pct: r(self.retorno_pct, 2),
            buy_hold_pct: r(self.buy_hold_pct, 2),
            operacoes: self.operacoes,
            acerto_pct: r(self.acerto_pct, 1),
            fator_lucro: self.fator_lucro.map(|f| r(f, 2)),
            drawdown_max_pct: r(self.drawdown_max_pct, 2),
            taxas: r(self.taxas, 2),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resultado {
    pub simbolo: String,
    pub capital_inicial: Decimal,
    pub capital_final: Decimal,
    pub operacoes: Vec<Operacao>,
    /// Capital marcado a mercado no fechamento de cada candle, a partir do 2º candle.
    pub curva: Vec<(DateTime<Utc>, Decimal)>,
    pub buy_hold_pct: Decimal,
    pub taxas_pagas: Decimal,
}

impl Resultado {
    pub fn resumo(&self) -> Resumo {
        let cem = Decimal::ONE_HUNDRED;
        let ops = &self.operacoes;
        let ganhos: Decimal = ops
            .iter()
            .map(|o| o.resultado)
            .filter(|r| *r > Decimal::ZERO)
            .sum();
        let n_ganhos = ops.iter().filter(|o| o.resultado > Decimal::ZERO).count();
        let tem_perda = ops.iter().any(|o| o.resultado <= Decimal::ZERO);
        let perdas: Decimal = ops
            .iter()
            .map(|o| o.resultado)
            .filter(|r| *r <= Decimal::ZERO)
            .map(|r| -r)
            .sum();
        let mut pico = None::<Decimal>;
        let mut drawdown = Decimal::ZERO;
        for &(_, v) in &self.curva {
            let p = pico.map_or(v, |p| p.max(v));
            pico = Some(p);
            if p > Decimal::ZERO {
                drawdown = drawdown.min((v / p - Decimal::ONE) * cem);
            }
        }
        Resumo {
            par: self.simbolo.clone(),
            retorno_pct: (self.capital_final / self.capital_inicial - Decimal::ONE) * cem,
            buy_hold_pct: self.buy_hold_pct,
            operacoes: ops.len(),
            acerto_pct: if ops.is_empty() {
                Decimal::ZERO
            } else {
                Decimal::from(n_ganhos) / Decimal::from(ops.len()) * cem
            },
            fator_lucro: (tem_perda && perdas > Decimal::ZERO).then(|| ganhos / perdas),
            drawdown_max_pct: drawdown,
            taxas: self.taxas_pagas,
        }
    }
}

/// Posição aberta durante a simulação.
#[derive(Debug, Clone, Copy)]
struct Aberta {
    lado: Lado,
    entrada_em: DateTime<Utc>,
    entrada: Decimal,
    qtd: Decimal,
    stop: Decimal,
    alvo: Option<Decimal>,
    /// Começa com −(taxa de entrada); recebe o PnL da saída.
    resultado: Decimal,
}

struct Simulacao<'a> {
    p: &'a Parametros,
    taxa: Decimal,
    slip: Decimal,
    capital: Decimal,
    taxas: Decimal,
    operacoes: Vec<Operacao>,
}

impl Simulacao<'_> {
    fn abrir(&mut self, em: DateTime<Utc>, lado: Lado, preco_bruto: Decimal) -> Option<Aberta> {
        let s = Decimal::from(lado.sinal());
        let preco = preco_bruto * (Decimal::ONE + s * self.slip);
        let qtd = tamanho_posicao(self.capital, preco, &self.p.risco, self.p.alavancagem);
        if qtd <= Decimal::ZERO {
            return None;
        }
        let custo = qtd * preco * self.taxa;
        self.capital -= custo;
        self.taxas += custo;
        let (stop, alvo) = precos_saida(preco, lado, &self.p.risco);
        Some(Aberta {
            lado,
            entrada_em: em,
            entrada: preco,
            qtd,
            stop,
            alvo,
            resultado: -custo,
        })
    }

    fn fechar(&mut self, a: Aberta, em: DateTime<Utc>, preco_bruto: Decimal, motivo: MotivoSaida) {
        let s = Decimal::from(a.lado.sinal());
        let preco = preco_bruto * (Decimal::ONE - s * self.slip);
        let custo = a.qtd * preco * self.taxa;
        let pnl = s * a.qtd * (preco - a.entrada) - custo;
        self.capital += pnl;
        self.taxas += custo;
        self.operacoes.push(Operacao {
            lado: a.lado,
            entrada_em: a.entrada_em,
            entrada: a.entrada,
            qtd: a.qtd,
            saida_em: em,
            saida: preco,
            motivo,
            resultado: a.resultado + pnl,
        });
    }
}

/// Simula sobre candles e sinais já calculados (um sinal por candle, na mesma ordem).
pub fn simular(
    candles: &[Candle],
    sinais: &[SaidaSinal],
    p: &Parametros,
    simbolo: &str,
) -> Result<Resultado, ErroBacktest> {
    if candles.len() != sinais.len() {
        return Err(ErroBacktest::TamanhosDiferentes {
            candles: candles.len(),
            sinais: sinais.len(),
        });
    }
    if let Some(i) =
        (1..candles.len()).find(|&i| candles[i].aberto_em() <= candles[i - 1].aberto_em())
    {
        return Err(ErroBacktest::ForaDeOrdem { indice: i });
    }
    let cem = Decimal::ONE_HUNDRED;
    let mut sim = Simulacao {
        p,
        taxa: p.taxa_pct / cem,
        slip: p.slippage_pct / cem,
        capital: p.capital_inicial,
        taxas: Decimal::ZERO,
        operacoes: Vec::new(),
    };
    let mut pos: Option<Aberta> = None;
    let mut curva = Vec::with_capacity(candles.len().saturating_sub(1));

    for i in 1..candles.len() {
        let c = &candles[i];
        let em = c.aberto_em();
        let ant = sinais[i - 1];

        // 1) sinal do candle anterior executado na abertura deste
        if let Some(a) = pos {
            let contrario = matches!(
                (a.lado, ant.sinal),
                (Lado::Comprado, Sinal::Venda) | (Lado::Vendido, Sinal::Compra)
            );
            if contrario {
                sim.fechar(a, em, c.abertura(), MotivoSaida::Cruzamento);
                pos = None;
            }
        }
        if pos.is_none() {
            let lado = match ant.sinal {
                Sinal::Compra if ant.permite_long => Some(Lado::Comprado),
                Sinal::Venda if p.mercado.permite_vendido() && ant.permite_short => {
                    Some(Lado::Vendido)
                }
                _ => None,
            };
            if let Some(lado) = lado {
                pos = sim.abrir(em, lado, c.abertura());
            }
        }

        // 2) stop antes de alvo, dentro do candle
        if let Some(a) = pos {
            let saida = match a.lado {
                Lado::Comprado => {
                    if c.minima() <= a.stop {
                        Some((c.abertura().min(a.stop), MotivoSaida::Stop))
                    } else {
                        a.alvo
                            .filter(|&t| c.maxima() >= t)
                            .map(|t| (c.abertura().max(t), MotivoSaida::Alvo))
                    }
                }
                Lado::Vendido => {
                    if c.maxima() >= a.stop {
                        Some((c.abertura().max(a.stop), MotivoSaida::Stop))
                    } else {
                        a.alvo
                            .filter(|&t| c.minima() <= t)
                            .map(|t| (c.abertura().min(t), MotivoSaida::Alvo))
                    }
                }
            };
            if let Some((preco, motivo)) = saida {
                sim.fechar(a, em, preco, motivo);
                pos = None;
            }
        }

        let aberto = pos.map_or(Decimal::ZERO, |a| {
            Decimal::from(a.lado.sinal()) * a.qtd * (c.fechamento() - a.entrada)
        });
        curva.push((em, sim.capital + aberto));
    }

    if let (Some(a), Some(u)) = (pos, candles.last()) {
        sim.fechar(a, u.aberto_em(), u.fechamento(), MotivoSaida::FimDoTeste);
        if let Some(fim) = curva.last_mut() {
            fim.1 = sim.capital;
        }
    }

    let buy_hold_pct = match (candles.get(1), candles.last()) {
        (Some(segundo), Some(u)) => (u.fechamento() / segundo.abertura() - Decimal::ONE) * cem,
        _ => Decimal::ZERO,
    };
    Ok(Resultado {
        simbolo: simbolo.to_owned(),
        capital_inicial: p.capital_inicial,
        capital_final: sim.capital,
        operacoes: sim.operacoes,
        curva,
        buy_hold_pct,
        taxas_pagas: sim.taxas,
    })
}

/// Calcula os sinais com a estratégia e simula.
pub fn rodar(
    candles: &[Candle],
    estrategia: &impl Estrategia,
    p: &Parametros,
    simbolo: &str,
) -> Result<Resultado, ErroBacktest> {
    let sinais = estrategia.sinais(candles)?;
    simular(candles, &sinais, p, simbolo)
}

#[cfg(test)]
mod testes;
