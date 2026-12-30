//! O binário `autotrade backtest` roda offline sobre `testdata/paridade/candles.csv` e grava o
//! mesmo resumo que o Python (R3.D3).

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::process::{Command, Output};

fn raiz() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Pasta temporária do teste, apagada ao fim (também se o teste falhar).
struct Pasta(PathBuf);

impl std::ops::Deref for Pasta {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pasta_temporaria(nome: &str) -> Pasta {
    let p = std::env::temp_dir().join(format!("autotrade-teste-{}-{nome}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    Pasta(p)
}

fn autotrade(pasta: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_autotrade"))
        .current_dir(pasta)
        .args(args)
        .output()
        .unwrap()
}

fn config() -> String {
    raiz().join("config/autotrade.toml").display().to_string()
}

fn candles() -> String {
    raiz()
        .join("testdata/paridade/candles.csv")
        .display()
        .to_string()
}

/// Linha do resumo gravado, sem a coluna `par` (que é o caminho do CSV).
fn resumo_gravado(arquivo: &PathBuf) -> (String, String) {
    let texto = std::fs::read_to_string(arquivo).unwrap();
    let mut l = texto.lines();
    let cab = l.next().unwrap().to_owned();
    let dados = l.next().unwrap();
    assert!(l.next().is_none());
    let (_, resto) = dados.split_once(',').unwrap();
    (cab, resto.to_owned())
}

/// O mesmo resumo do JSON da referência, no formato do CSV.
fn resumo_python(arquivo: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(raiz().join("testdata/paridade").join(arquivo)).unwrap(),
    )
    .unwrap();
    let r = &v["resumo"];
    let f = |k: &str| {
        let x = r[k].as_f64().unwrap();
        format!("{x:?}")
    };
    let fator = r["fator_lucro"]
        .as_f64()
        .map(|x| format!("{x:?}"))
        .unwrap_or_default();
    format!(
        "{},{},{},{},{fator},{},{}",
        f("retorno_%"),
        f("buy&hold_%"),
        r["operacoes"],
        f("acerto_%"),
        f("drawdown_max_%"),
        f("taxas")
    )
}

#[test]
fn backtest_spot_offline_grava_o_resumo_padrao() {
    let pasta = pasta_temporaria("spot");
    let out = autotrade(
        &pasta,
        &["--config", &config(), "backtest", "--csv", &candles()],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let texto = String::from_utf8_lossy(&out.stdout);
    assert!(
        texto.contains("Backtest spot | 1h | 1200 candles | EMA 9/21"),
        "{texto}"
    );
    let (cab, linha) = resumo_gravado(&pasta.join("logs/backtest_resultado.csv"));
    assert_eq!(
        cab,
        "par,retorno_%,buy&hold_%,operacoes,acerto_%,fator_lucro,drawdown_max_%,taxas"
    );
    assert_eq!(linha, resumo_python("backtest_spot.json"));
    assert_eq!(linha, "-3.23,10.84,18,33.3,0.59,-6.76,8.99");
}

#[test]
fn mercado_e_timeframe_pela_linha_de_comando() {
    let pasta = pasta_temporaria("futuros");
    // opções globais também valem depois do subcomando
    let out = autotrade(
        &pasta,
        &[
            "backtest",
            "--csv",
            &candles(),
            "--config",
            &config(),
            "--mercado",
            "futuros",
            "--timeframe",
            "1h",
            "--saida",
            "r.csv",
        ],
    );
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("Backtest futuros | 1h"));
    let (_, linha) = resumo_gravado(&pasta.join("r.csv"));
    assert_eq!(linha, resumo_python("backtest_futuros.json"));
}

#[test]
fn sem_csv_falha_sem_tentar_a_rede() {
    let pasta = pasta_temporaria("sem-csv");
    let out = autotrade(&pasta, &["--config", &config(), "backtest"]);
    assert!(!out.status.success());
    let erro = String::from_utf8_lossy(&out.stderr);
    assert!(erro.contains("--csv"), "{erro}");
    assert!(!pasta.join("logs").exists());
}

#[test]
fn entradas_invalidas_falham() {
    let pasta = pasta_temporaria("invalidas");
    for args in [
        vec!["--config", "nao-existe.toml", "backtest", "--csv", "x.csv"],
        vec!["--mercado", "margem", "backtest"],
        vec![
            "--config",
            &config(),
            "--timeframe",
            "1M",
            "backtest",
            "--csv",
            &candles(),
        ],
        vec!["--config", &config(), "backtest", "--csv", "nao-existe.csv"],
        vec!["real"],
        vec!["paper"],
    ] {
        let out = autotrade(&pasta, &args);
        assert!(!out.status.success(), "{args:?} deveria falhar");
    }
}
