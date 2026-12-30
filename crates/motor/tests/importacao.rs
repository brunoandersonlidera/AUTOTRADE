//! Importação das posições do robô Python (R7.D4): o arquivo `estado/<modo>_spot.json` vira
//! posição do robô Rust, sem perda, e o laço passa a cuidar dela. Nada vai à rede.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use autotrade_armazenamento::{Banco, Protecao};
use autotrade_dominio::config::{ConfigRisco, Timeframe};
use autotrade_dominio::{Ambiente, Candle, DateTime, Decimal, Mercado, Simbolo, Utc};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::{ExchangeFalsa, RegrasSimbolo};
use autotrade_motor::{
    ConfigRobo, DestinoImportacao, ErroMotor, Evento, MotivoSaida, RelatorioImportacao,
    ResultadoEmissao, Robo, VENUE_PAPER, importar_estado_python, ler_estado_python,
    saldos_do_razao,
};
use autotrade_risco::{LimitesVenue, PoliticaRisco};
use chrono::{Duration, TimeZone};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn agora() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 12, 1, 0).unwrap()
}

struct Pasta(PathBuf);

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pasta(nome: &str) -> Pasta {
    let p = std::env::temp_dir().join(format!("autotrade-imp-{}-{nome}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    Pasta(p)
}

fn destino(venue: &str, capital_paper: Option<&str>) -> DestinoImportacao {
    DestinoImportacao {
        venue: venue.into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        moeda_cotacao: "USDT".into(),
        capital_inicial_paper: capital_paper.map(d),
    }
}

/// Como `json.dumps(estado, indent=2)` do Python grava (floats pelo `repr`).
const DEMO_SPOT: &str = r#"{
  "posicoes": {
    "BTC/USDT": {
      "simbolo": "BTC/USDT",
      "lado": 1,
      "qtd": 0.5,
      "entrada": 110.25,
      "stop": 108.0,
      "alvo": null,
      "aberta_em": "2026-12-29T08:00:00+00:00"
    }
  },
  "dia": "2026-12-30",
  "capital_inicio_dia": 1061.5,
  "ultimo_candle": {
    "BTC/USDT": 1767081600000
  }
}"#;

fn regras() -> RegrasSimbolo {
    RegrasSimbolo {
        simbolo: btc(),
        qtd_minima: d("0.001"),
        qtd_maxima: d("9000"),
        passo_qtd: d("0.00001"),
        passo_preco: d("0.01"),
        nocional_minimo: d("5"),
    }
}

fn plana() -> Vec<Candle> {
    let ultimo = Utc.with_ymd_and_hms(2026, 12, 30, 11, 0, 0).unwrap();
    (0..300)
        .map(|i| {
            let a = ultimo - Duration::hours(299 - i);
            let c = d("107");
            Candle::novo(a, a + Duration::hours(1), c, c, c, c, d("1"), true).unwrap()
        })
        .collect()
}

fn config(venue: &str) -> ConfigRobo {
    let risco = ConfigRisco::default();
    let l = LimitesVenue::da_config(&risco)
        .unwrap()
        .com_orcamento("USDT", d("1000"))
        .unwrap();
    ConfigRobo {
        venue: venue.into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        pares: vec![btc()],
        moeda_cotacao: "USDT".into(),
        timeframe: Timeframe::novo("1h").unwrap(),
        estrategia: EmaCross::nova(2, 4, None).unwrap(),
        mercado: Mercado::Spot,
        alavancagem: 1,
        politica: PoliticaRisco::nova(1).com_venue(venue, l),
        risco,
        reconciliacao: Default::default(),
        prazo_preparada: Duration::hours(2),
    }
}

#[test]
fn posicao_do_python_e_vendida_no_stop_pelo_laco() {
    let p = pasta("stop");
    let arquivo = p.0.join("demo_spot.json");
    std::fs::write(&arquivo, DEMO_SPOT).unwrap();
    let mut b = Banco::em_memoria().unwrap();
    let r = importar_estado_python(&mut b, &arquivo, &destino("binance", None), agora()).unwrap();
    assert_eq!(
        r,
        RelatorioImportacao::Importada {
            posicoes: vec![btc()]
        }
    );
    let pos = b
        .posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap();
    assert_eq!(pos.len(), 1);
    assert_eq!((pos[0].qtd, pos[0].entrada), (d("0.5"), d("110.25")));
    assert_eq!(
        pos[0].protecao,
        Some(Protecao {
            stop: d("108.0"),
            alvo: None
        })
    );
    // a base do dia do Python (de hoje) vale
    let base = b
        .base_do_dia("binance", Ambiente::Demo, "principal", agora(), d("1"))
        .unwrap();
    assert_eq!(base.capital_inicio, d("1061.5"));

    // preço 107 abaixo do stop 108: o laço vende a posição importada, e só ela
    let f = ExchangeFalsa::nova();
    f.definir_conta("binance", "principal")
        .definir_regras(regras())
        .definir_preco(&btc(), d("107"))
        .definir_saldo("USDT", d("1000"), Decimal::ZERO)
        .definir_saldo("BTC", d("0.5"), Decimal::ZERO)
        .definir_candles(&btc(), Timeframe::novo("1h").unwrap(), plana())
        .definir_agora(agora());
    let rel = Robo::novo(config("binance"), &mut b, &f)
        .unwrap()
        .ciclo(agora())
        .unwrap();
    let saidas: Vec<_> = rel
        .eventos
        .iter()
        .filter_map(|e| match e {
            Evento::Saida {
                motivo,
                qtd,
                resultado,
                ..
            } => Some((*motivo, *qtd, resultado.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(saidas.len(), 1, "{:?}", rel.eventos);
    assert_eq!((saidas[0].0, saidas[0].1), (MotivoSaida::Stop, d("0.5")));
    assert!(
        matches!(saidas[0].2, ResultadoEmissao::Aceita { .. }),
        "{:?}",
        saidas[0].2
    );
    assert!(
        !rel.eventos
            .iter()
            .any(|e| matches!(e, Evento::Entrada { .. }))
    );
    assert!(
        b.posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Spot)
            .unwrap()
            .is_empty()
    );
    // o arquivo do Python não foi tocado
    assert_eq!(std::fs::read_to_string(&arquivo).unwrap(), DEMO_SPOT);
}

#[test]
fn paper_do_python_continua_com_o_mesmo_capital() {
    let p = pasta("paper");
    let arquivo = p.0.join("paper_spot.json");
    std::fs::write(
        &arquivo,
        r#"{"posicoes": {"BTC/USDT": {"simbolo": "BTC/USDT", "lado": 1, "qtd": 0.5,
            "entrada": 100.0, "stop": 90.0, "alvo": 130.5,
            "aberta_em": "2026-12-29T08:00:00+00:00"}},
            "dia": "2026-12-29", "capital_inicio_dia": 990.0, "ultimo_candle": {},
            "caixa": 1003.5}"#,
    )
    .unwrap();
    let mut b = Banco::em_memoria().unwrap();
    importar_estado_python(
        &mut b,
        &arquivo,
        &destino(VENUE_PAPER, Some("1000")),
        agora(),
    )
    .unwrap();
    let s = saldos_do_razao(&b, Ambiente::Demo, "principal", "USDT", d("1000")).unwrap();
    // cotação livre = caixa − qtd × entrada; capital a 107 = 953.5 + 53.5 = 1007, o mesmo
    // que o Python calcula (caixa + qtd × (107 − entrada)).
    assert_eq!(s.get("USDT"), Some(&d("953.5")));
    assert_eq!(s.get("BTC"), Some(&d("0.5")));
    // base de ontem não é importada
    let base = b
        .base_do_dia(VENUE_PAPER, Ambiente::Demo, "principal", agora(), d("1007"))
        .unwrap();
    assert_eq!(base.capital_inicio, d("1007"));
}

#[test]
fn floats_do_python_viram_o_decimal_que_ele_escreveu() {
    let json = r#"{"posicoes": {"ETH/USDT": {"simbolo": "ETH/USDT", "lado": 1,
        "qtd": 0.30000000000000004, "entrada": 1e-05, "stop": 123456789.123,
        "alvo": 2, "aberta_em": "2026-12-29T08:00:00Z"}}}"#;
    let imp = ler_estado_python(
        "x.json",
        json.as_bytes(),
        &destino("binance", None),
        agora(),
    )
    .unwrap();
    let p = &imp.posicoes[0];
    assert_eq!(p.qtd.to_string(), "0.30000000000000004");
    assert_eq!(p.entrada, d("0.00001"));
    assert_eq!(p.protecao.stop.to_string(), "123456789.123");
    assert_eq!(p.protecao.alvo, Some(d("2")));
    assert_eq!(imp.sha256.len(), 64);
    assert!(imp.caixa.is_none(), "fora do paper o caixa não conta");
    assert!(imp.base_do_dia.is_none());
}

#[test]
fn arquivo_invalido_nao_grava_nada() {
    let pos = |campos: &str| {
        format!(
            r#"{{"posicoes": {{"BTC/USDT": {{"simbolo": "BTC/USDT", "lado": 1, "qtd": 0.5,
            "entrada": 100.0, "stop": 90.0, "alvo": null,
            "aberta_em": "2026-12-29T08:00:00+00:00"{campos}}}}}, "caixa": 10.0}}"#
        )
    };
    let casos = [
        ("{".to_owned(), "JSON inválido"),
        (r#"{"dia": ""}"#.to_owned(), "JSON inválido"),
        (pos(r#", "extra": 1"#), "JSON inválido"),
        (pos("").replace(r#""lado": 1"#, r#""lado": -1"#), "lado -1"),
        (
            pos("").replace(r#""BTC/USDT": {"#, r#""ETH/USDT": {"#),
            "chave",
        ),
        (pos("").replace("BTC/USDT", "BTC/BRL"), "moeda de cotação"),
        (pos("").replace("BTC/USDT", "BTCUSDT"), "BASE/COTAÇÃO"),
        (
            pos("").replace("2026-12-29T08:00:00+00:00", "ontem"),
            "aberta_em",
        ),
        (
            pos("").replace(r#""qtd": 0.5"#, r#""qtd": 0.0"#),
            "maiores que zero",
        ),
    ];
    for (json, esperado) in &casos {
        let p = pasta("invalido");
        let arquivo = p.0.join("demo_spot.json");
        std::fs::write(&arquivo, json).unwrap();
        let mut b = Banco::em_memoria().unwrap();
        let e = importar_estado_python(&mut b, &arquivo, &destino("binance", None), agora())
            .unwrap_err();
        assert!(e.to_string().contains(esperado), "{json}: {e}");
        assert_eq!(b.total_fills().unwrap(), 0, "{json}");
    }
    // paper: sem caixa, ou com caixa que não cobre a posição
    let sem_caixa = pos("").replace(r#", "caixa": 10.0"#, "");
    for (json, esperado) in [(sem_caixa, "sem caixa"), (pos(""), "não cobre")] {
        let e = ler_estado_python(
            "paper_spot.json",
            json.as_bytes(),
            &destino(VENUE_PAPER, Some("1000")),
            agora(),
        )
        .unwrap_err();
        assert!(
            matches!(&e, ErroMotor::Importacao(m) if m.contains(esperado)),
            "{e}"
        );
    }
}

#[test]
fn sem_arquivo_reimportacao_e_arquivo_que_mudou() {
    let p = pasta("reimporta");
    let arquivo = p.0.join("demo_spot.json");
    let mut b = Banco::em_memoria().unwrap();
    let dest = destino("binance", None);
    assert_eq!(
        importar_estado_python(&mut b, &arquivo, &dest, agora()).unwrap(),
        RelatorioImportacao::SemArquivo
    );
    std::fs::write(&arquivo, DEMO_SPOT).unwrap();
    importar_estado_python(&mut b, &arquivo, &dest, agora()).unwrap();
    // reinício: o mesmo arquivo não é importado de novo
    assert_eq!(
        importar_estado_python(&mut b, &arquivo, &dest, agora() + Duration::hours(1)).unwrap(),
        RelatorioImportacao::JaImportada { em: agora() }
    );
    assert_eq!(b.total_fills().unwrap(), 1);
    // o Python rodou de novo e mudou o arquivo: erro, nada muda
    std::fs::write(&arquivo, DEMO_SPOT.replace("0.5", "0.7")).unwrap();
    let e = importar_estado_python(&mut b, &arquivo, &dest, agora()).unwrap_err();
    assert!(e.to_string().contains("mudou"), "{e}");
    assert_eq!(b.total_fills().unwrap(), 1);
    let pos = b
        .posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap();
    assert_eq!(pos[0].qtd, d("0.5"));
}
