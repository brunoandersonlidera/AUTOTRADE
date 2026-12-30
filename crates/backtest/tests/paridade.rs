//! Paridade com a referência Python (R3.D2): `testdata/paridade/backtest_*.json`.
//! Operações idênticas (ts, lado, motivo); preços, quantidade e resultado com erro relativo
//! < 1e-9; métricas com diferença < 0,01 ponto percentual; resumo arredondado idêntico.

// Arquivo só de testes: as funções auxiliares não têm #[test], então o clippy.toml não as libera.
#![allow(clippy::unwrap_used, clippy::field_reassign_with_default)]

use std::path::PathBuf;
use std::str::FromStr;

use autotrade_backtest::{Parametros, Resultado, carregar_csv, rodar};
use autotrade_dominio::config::{Config, Timeframe};
use autotrade_dominio::{Decimal, Lado, Mercado};
use autotrade_estrategia::EmaCross;
use serde_json::Value;

fn paridade(arquivo: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata/paridade")
        .join(arquivo)
}

fn f(d: Decimal) -> f64 {
    d.to_string().parse().unwrap()
}

fn dec(v: &Value) -> Decimal {
    Decimal::from_str(&v.to_string()).unwrap()
}

/// Config a partir de `parametros` do JSON (que é o config.yaml da referência).
fn config(p: &Value) -> Config {
    let mut c = Config::default();
    c.mercado = p["mercado"].as_str().unwrap().parse().unwrap();
    let e = &p["estrategia"];
    c.estrategia.ema_rapida = e["ema_rapida"].as_u64().unwrap() as u32;
    c.estrategia.ema_lenta = e["ema_lenta"].as_u64().unwrap() as u32;
    c.estrategia.filtro_tendencia = e["filtro_tendencia"].as_bool().unwrap();
    c.estrategia.ema_tendencia = e["ema_tendencia"].as_u64().unwrap() as u32;
    let r = &p["risco"];
    c.risco.risco_por_operacao_pct = dec(&r["risco_por_operacao_pct"]);
    c.risco.stop_loss_pct = dec(&r["stop_loss_pct"]);
    c.risco.take_profit_pct = (!r["take_profit_pct"].is_null()).then(|| dec(&r["take_profit_pct"]));
    c.risco.max_alocacao_por_posicao_pct = dec(&r["max_alocacao_por_posicao_pct"]);
    c.futuros.alavancagem = p["futuros"]["alavancagem"].as_u64().unwrap() as u32;
    let k = &p["custos"];
    c.custos.taxa_spot_pct = dec(&k["taxa_spot_pct"]);
    c.custos.taxa_futuros_pct = dec(&k["taxa_futuros_pct"]);
    c.custos.slippage_pct = dec(&k["slippage_pct"]);
    c.backtest.capital_inicial = dec(&p["capital_inicial"]);
    c.validar().unwrap();
    c
}

fn rodar_arquivo(arquivo: &str) -> (Value, Resultado) {
    let esperado: Value =
        serde_json::from_str(&std::fs::read_to_string(paridade(arquivo)).unwrap()).unwrap();
    let cfg = config(&esperado["parametros"]);
    let candles = carregar_csv(&paridade("candles.csv"), Timeframe::novo("1h").unwrap()).unwrap();
    let r = rodar(
        &candles,
        &EmaCross::de_config(&cfg.estrategia).unwrap(),
        &Parametros::de_config(&cfg),
        "SINTETICO/USDT",
    )
    .unwrap();
    (esperado, r)
}

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs().max(1.0)
}

fn conferir(arquivo: &str, mercado: Mercado) {
    let (e, r) = rodar_arquivo(arquivo);
    assert_eq!(
        e["parametros"]["mercado"].as_str().unwrap(),
        mercado.to_string()
    );

    // operações: ts, lado e motivo idênticos
    let ops_e = e["operacoes"].as_array().unwrap();
    assert_eq!(r.operacoes.len(), ops_e.len(), "{arquivo}: nº de operações");
    let ts = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut pior = 0.0f64;
    for (i, (o, x)) in r.operacoes.iter().zip(ops_e).enumerate() {
        let lado = match o.lado {
            Lado::Comprado => 1,
            Lado::Vendido => -1,
        };
        assert_eq!(lado, x["lado"].as_i64().unwrap(), "{arquivo} op {i}: lado");
        assert_eq!(
            ts(o.entrada_em),
            x["entrada_ts"].as_str().unwrap(),
            "{arquivo} op {i}: entrada_ts"
        );
        assert_eq!(
            ts(o.saida_em),
            x["saida_ts"].as_str().unwrap(),
            "{arquivo} op {i}: saida_ts"
        );
        assert_eq!(
            o.motivo.como_str(),
            x["motivo"].as_str().unwrap(),
            "{arquivo} op {i}: motivo"
        );
        for (nome, v) in [
            ("entrada", o.entrada),
            ("qtd", o.qtd),
            ("saida", o.saida),
            ("resultado", o.resultado),
        ] {
            let d = rel(f(v), x[nome].as_f64().unwrap());
            pior = pior.max(d);
            assert!(d < 1e-9, "{arquivo} op {i}: {nome} {v} vs {}", x[nome]);
        }
    }

    // métricas brutas: diferença < 0,01 p.p.
    let s = r.resumo();
    let m = &e["metricas_brutas"];
    assert_eq!(s.operacoes as u64, m["operacoes"].as_u64().unwrap());
    let mut pior_pp = 0.0f64;
    for (nome, v) in [
        ("retorno_pct", s.retorno_pct),
        ("buy_hold_pct", s.buy_hold_pct),
        ("acerto_pct", s.acerto_pct),
        ("drawdown_max_pct", s.drawdown_max_pct),
        ("taxas", s.taxas),
        ("capital_final", r.capital_final),
    ] {
        let d = (f(v) - m[nome].as_f64().unwrap()).abs();
        pior_pp = pior_pp.max(d);
        assert!(d < 0.01, "{arquivo}: {nome} {v} vs {}", m[nome]);
    }
    match (s.fator_lucro, m["fator_lucro"].as_f64()) {
        (Some(a), Some(b)) => assert!((f(a) - b).abs() < 0.01, "{arquivo}: fator_lucro"),
        (None, None) => {}
        (a, b) => panic!("{arquivo}: fator_lucro {a:?} vs {b:?}"),
    }

    // resumo arredondado, campo a campo, igual ao `Resultado.resumo()` do Python
    let a = s.arredondado();
    let z = &e["resumo"];
    let igual = |nome: &str, v: Decimal| {
        assert_eq!(f(v), z[nome].as_f64().unwrap(), "{arquivo}: resumo {nome}");
    };
    igual("retorno_%", a.retorno_pct);
    igual("buy&hold_%", a.buy_hold_pct);
    igual("acerto_%", a.acerto_pct);
    igual("drawdown_max_%", a.drawdown_max_pct);
    igual("taxas", a.taxas);
    assert_eq!(a.fator_lucro.map(f), z["fator_lucro"].as_f64());
    assert_eq!(a.operacoes as u64, z["operacoes"].as_u64().unwrap());

    println!(
        "{arquivo}: {} operações; maior erro relativo nas operações {pior:.2e}; maior diferença nas métricas {pior_pp:.2e}",
        r.operacoes.len()
    );
}

#[test]
fn paridade_spot() {
    conferir("backtest_spot.json", Mercado::Spot);
}

#[test]
fn paridade_futuros() {
    conferir("backtest_futuros.json", Mercado::Futuros);
}

#[test]
fn paridade_spot_alvo6() {
    conferir("backtest_spot_alvo6.json", Mercado::Spot);
}

#[test]
fn paridade_futuros_alvo6() {
    conferir("backtest_futuros_alvo6.json", Mercado::Futuros);
}

#[test]
fn arquivos_cobrem_todos_os_motivos() {
    // garante que a paridade exercita cruzamento, stop, alvo e fim do teste
    let mut motivos = std::collections::BTreeSet::new();
    for a in [
        "backtest_spot.json",
        "backtest_futuros.json",
        "backtest_spot_alvo6.json",
        "backtest_futuros_alvo6.json",
    ] {
        for o in rodar_arquivo(a).1.operacoes {
            motivos.insert(o.motivo.como_str());
        }
    }
    assert_eq!(
        motivos.into_iter().collect::<Vec<_>>(),
        vec!["alvo", "cruzamento", "fim do teste", "stop"]
    );
}
