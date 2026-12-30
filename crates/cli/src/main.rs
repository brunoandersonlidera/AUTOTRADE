//! Binário `autotrade`: `backtest` (offline, com CSV), `paper` (dinheiro fictício, dados
//! públicos), `real` (conta demo por padrão; dinheiro real só com `testnet = false`,
//! `--confirmo-dinheiro-real` e digitando `OPERAR`) e `operador` (intenções em conciliação).
//!
//! ```text
//! autotrade backtest --csv testdata/paridade/candles.csv
//! autotrade --mercado futuros --timeframe 1h backtest --csv meus_dados.csv
//! autotrade paper
//! autotrade real
//! autotrade operador pendentes --banco estado/binance-demo.db
//! ```

mod vivo;

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use autotrade_backtest::{Parametros, Resumo, carregar_csv, rodar};
use autotrade_dominio::config::{Config, Timeframe};
use autotrade_dominio::{Decimal, Mercado};
use autotrade_estrategia::EmaCross;
use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "autotrade",
    version,
    about = "Lidera Auto Trade: robô EMA Cross para a Binance"
)]
struct Cli {
    /// Arquivo de configuração.
    #[arg(long, global = true, default_value = "config/autotrade.toml")]
    config: PathBuf,
    /// Sobrescreve o `mercado` do arquivo de configuração.
    #[arg(long, global = true, value_enum)]
    mercado: Option<MercadoArg>,
    /// Sobrescreve o `timeframe` do arquivo de configuração (1m, 5m, 15m, 1h, 4h, 1d...).
    #[arg(long, global = true)]
    timeframe: Option<String>,
    #[command(subcommand)]
    comando: Comando,
}

#[derive(Clone, Copy, ValueEnum)]
enum MercadoArg {
    Spot,
    Futuros,
}

#[derive(Clone, Copy, ValueEnum)]
enum AmbienteArg {
    Demo,
    Producao,
}

#[derive(Subcommand)]
enum Comando {
    /// Testa a estratégia num histórico de candles (offline).
    Backtest {
        /// CSV com colunas ts, open, high, low, close, volume (ts = abertura do candle).
        #[arg(long)]
        csv: Option<PathBuf>,
        /// Onde gravar o resumo.
        #[arg(long, default_value = "logs/backtest_resultado.csv")]
        saida: PathBuf,
    },
    /// Robô ao vivo com dinheiro fictício: dados públicos da Binance, ordens simuladas.
    Paper {
        /// Banco do paper (padrão `estado/paper.db`). Disco local, nunca pasta de rede (nem
        /// unidade mapeada); um processo por banco.
        #[arg(long)]
        banco: Option<PathBuf>,
        /// Identificador da conta simulada.
        #[arg(long, default_value = "paper")]
        conta: String,
        /// Para depois de N ciclos (padrão: não para).
        #[arg(long)]
        ciclos: Option<u64>,
        /// Pasta do `estado/*.json` do robô Python: as posições abertas lá são importadas uma
        /// vez, antes do primeiro ciclo (o arquivo nunca é alterado).
        #[arg(long, default_value = "estado")]
        estado_python: PathBuf,
    },
    /// Robô ao vivo na Binance. Com `testnet = true` (padrão) usa a conta demo.
    Real {
        /// Exigida com `testnet = false` (dinheiro real); depois é preciso digitar OPERAR.
        #[arg(long)]
        confirmo_dinheiro_real: bool,
        /// Banco da conta (padrão `estado/binance-demo.db` ou `estado/binance-producao.db`).
        /// Disco local, nunca pasta de rede (nem unidade mapeada); um processo por banco.
        #[arg(long)]
        banco: Option<PathBuf>,
        /// Identificador da conta (vai em cada intenção e fill).
        #[arg(long, default_value = "principal")]
        conta: String,
        /// Para depois de N ciclos (padrão: não para).
        #[arg(long)]
        ciclos: Option<u64>,
        /// Pasta do `estado/*.json` do robô Python: as posições abertas lá são importadas uma
        /// vez, antes do primeiro ciclo (o arquivo nunca é alterado).
        #[arg(long, default_value = "estado")]
        estado_python: PathBuf,
    },
    /// Comandos do operador sobre um banco (podem rodar com o robô ligado).
    Operador {
        /// Banco a consultar ou alterar.
        #[arg(long)]
        banco: PathBuf,
        #[command(subcommand)]
        acao: AcaoOperador,
    },
}

#[derive(Subcommand)]
enum AcaoOperador {
    /// Lista as intenções em EM_CONCILIACAO (o robô não resolve sozinho).
    Pendentes,
    /// Rejeita uma intenção em EM_CONCILIACAO, com autor e motivo gravados.
    Rejeitar {
        #[arg(long)]
        decision_id: String,
        #[arg(long)]
        autor: String,
        #[arg(long)]
        motivo: String,
    },
    /// Lista as vendas feitas fora do robô (no site ou no app) nas posições do robô e ainda
    /// não liberadas.
    VendasManuais,
    /// Libera parte de uma posição do robô vendida fora dele: sai da posição e o orçamento
    /// proporcional volta. Até o vendido à mão e não liberado, nunca mais que a posição.
    Liberar {
        /// Par no formato BASE/COTACAO, por exemplo BTC/USDT.
        #[arg(long)]
        simbolo: String,
        #[arg(long)]
        qtd: String,
        #[arg(long)]
        autor: String,
        #[arg(long)]
        motivo: String,
        /// Só se o banco tiver mais de uma conta do robô.
        #[arg(long)]
        venue: Option<String>,
        #[arg(long, value_enum)]
        ambiente: Option<AmbienteArg>,
        #[arg(long)]
        conta: Option<String>,
    },
}

fn carregar_config(cli: &Cli) -> Result<Config> {
    let texto = fs::read_to_string(&cli.config).with_context(|| {
        format!(
            "não foi possível ler a configuração {}",
            cli.config.display()
        )
    })?;
    let mut cfg = Config::de_toml(&texto)
        .with_context(|| format!("configuração inválida em {}", cli.config.display()))?;
    if let Some(m) = cli.mercado {
        cfg.mercado = match m {
            MercadoArg::Spot => Mercado::Spot,
            MercadoArg::Futuros => Mercado::Futuros,
        };
    }
    if let Some(t) = &cli.timeframe {
        cfg.timeframe = Timeframe::novo(t)?;
    }
    cfg.validar()?;
    Ok(cfg)
}

/// Número como o Python imprime um float: sem zeros à direita, mas com ao menos uma casa.
fn num(d: Decimal) -> String {
    let s = d.normalize().to_string();
    if s.contains('.') { s } else { format!("{s}.0") }
}

const CABECALHO: [&str; 8] = [
    "par",
    "retorno_%",
    "buy&hold_%",
    "operacoes",
    "acerto_%",
    "fator_lucro",
    "drawdown_max_%",
    "taxas",
];

fn linha(r: &Resumo) -> [String; 8] {
    [
        r.par.clone(),
        num(r.retorno_pct),
        num(r.buy_hold_pct),
        r.operacoes.to_string(),
        num(r.acerto_pct),
        r.fator_lucro.map(num).unwrap_or_default(),
        num(r.drawdown_max_pct),
        num(r.taxas),
    ]
}

fn gravar(caminho: &Path, resumos: &[Resumo]) -> Result<()> {
    if let Some(pasta) = caminho.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(pasta)
            .with_context(|| format!("não foi possível criar {}", pasta.display()))?;
    }
    let mut w = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_path(caminho)
        .with_context(|| format!("não foi possível gravar {}", caminho.display()))?;
    w.write_record(CABECALHO)?;
    for r in resumos {
        w.write_record(linha(r))?;
    }
    w.flush()?;
    Ok(())
}

fn imprimir(resumos: &[Resumo]) {
    let linhas: Vec<[String; 8]> = resumos.iter().map(linha).collect();
    let largura: Vec<usize> = (0..8)
        .map(|i| {
            linhas
                .iter()
                .map(|l| l[i].chars().count())
                .chain([CABECALHO[i].chars().count()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    let fmt = |cols: Vec<&str>| {
        cols.iter()
            .zip(&largura)
            .enumerate()
            .map(|(i, (c, w))| {
                if i == 0 {
                    format!("{c:<w$}")
                } else {
                    format!("{c:>w$}")
                }
            })
            .collect::<Vec<_>>()
            .join("  ")
    };
    println!("{}", fmt(CABECALHO.to_vec()));
    for l in &linhas {
        println!("{}", fmt(l.iter().map(String::as_str).collect()));
    }
}

fn backtest(cfg: &Config, csv: Option<&Path>, saida: &Path) -> Result<()> {
    let Some(csv) = csv else {
        bail!(
            "informe --csv com o histórico de candles; o download direto da Binance chega na R6 \
             (este comando roda só offline)"
        );
    };
    let candles = carregar_csv(csv, cfg.timeframe)?;
    let e = &cfg.estrategia;
    let filtro = if e.filtro_tendencia {
        format!(" | filtro EMA {}", e.ema_tendencia)
    } else {
        String::new()
    };
    println!(
        "Backtest {} | {} | {} candles | EMA {}/{}{filtro} | {}",
        cfg.mercado,
        cfg.timeframe,
        candles.len(),
        e.ema_rapida,
        e.ema_lenta,
        csv.display()
    );
    let par = csv.display().to_string();
    let r = rodar(
        &candles,
        &EmaCross::de_config(e)?,
        &Parametros::de_config(cfg),
        &par,
    )?;
    let resumos = [r.resumo().arredondado()];
    imprimir(&resumos);
    gravar(saida, &resumos)?;
    println!("Resumo gravado em {}", saida.display());
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = carregar_config(&cli)?;
    match &cli.comando {
        Comando::Backtest { csv, saida } => backtest(&cfg, csv.as_deref(), saida),
        Comando::Paper {
            banco,
            conta,
            ciclos,
            estado_python,
        } => vivo::paper(
            &cfg,
            &vivo::OpcoesVivo {
                banco: banco.clone(),
                conta: conta.clone(),
                ciclos: *ciclos,
                estado_python: estado_python.clone(),
            },
        ),
        Comando::Real {
            confirmo_dinheiro_real,
            banco,
            conta,
            ciclos,
            estado_python,
        } => vivo::real(
            &cfg,
            *confirmo_dinheiro_real,
            &vivo::OpcoesVivo {
                banco: banco.clone(),
                conta: conta.clone(),
                ciclos: *ciclos,
                estado_python: estado_python.clone(),
            },
        ),
        Comando::Operador { banco, acao } => operador(banco, acao),
    }
}

fn operador(banco: &Path, acao: &AcaoOperador) -> Result<()> {
    vivo::conferir_caminho_local(banco)?;
    if !banco.exists() {
        bail!("banco {} não existe", banco.display());
    }
    let mut b = autotrade_armazenamento::Banco::abrir(banco)
        .with_context(|| format!("não foi possível abrir o banco {}", banco.display()))?;
    match acao {
        AcaoOperador::Pendentes => {
            let linhas = vivo::pendentes(&b)?;
            if linhas.is_empty() {
                println!("Nenhuma intenção em EM_CONCILIACAO.");
            }
            for l in linhas {
                println!("{l}");
            }
        }
        AcaoOperador::Rejeitar {
            decision_id,
            autor,
            motivo,
        } => {
            vivo::rejeitar(&mut b, decision_id, autor, motivo)?;
            println!("{decision_id}: EM_CONCILIACAO → REJEITADA (autor {autor}).");
        }
        AcaoOperador::VendasManuais => {
            let linhas = vivo::vendas_manuais(&b)?;
            if linhas.is_empty() {
                println!("Nenhuma venda manual a liberar.");
            }
            for l in linhas {
                println!("{l}");
            }
        }
        AcaoOperador::Liberar {
            simbolo,
            qtd,
            autor,
            motivo,
            venue,
            ambiente,
            conta,
        } => {
            let linha = vivo::liberar(
                &mut b,
                &vivo::OpcoesLiberar {
                    simbolo,
                    qtd,
                    autor,
                    motivo,
                    venue: venue.as_deref(),
                    ambiente: ambiente.map(|a| match a {
                        AmbienteArg::Demo => autotrade_dominio::Ambiente::Demo,
                        AmbienteArg::Producao => autotrade_dominio::Ambiente::Producao,
                    }),
                    conta: conta.as_deref(),
                },
            )?;
            println!("{linha}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn numeros_como_no_python() {
        let d = |s: &str| Decimal::from_str(s).unwrap();
        assert_eq!(num(d("50")), "50.0");
        assert_eq!(num(d("33.30")), "33.3");
        assert_eq!(num(d("-6.76")), "-6.76");
        assert_eq!(num(d("0")), "0.0");
    }
}
