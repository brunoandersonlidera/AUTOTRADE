//! R6.D1: dados públicos contra um `wiremock` local. Respostas sintéticas no formato da
//! documentação conferida em 30/12/2026; nenhum teste chama a Binance.
//!
//! O cliente é bloqueante: o servidor falso roda num `tokio` próprio e o cliente é chamado
//! fora dele.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use autotrade_binance::{ClienteBinance, ErroBinance, candidato_auto, nome_binance};
use autotrade_dominio::config::{Pares, Timeframe};
use autotrade_dominio::{DateTime, Decimal, Simbolo, Utc};
use autotrade_exchange::{ErroConsulta, RegrasSimbolo};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const INFO: &str = include_str!("respostas/exchange_info.json");
const TICKER: &str = include_str!("respostas/ticker_24hr.json");

/// 2027-01-01T00:00:00Z em ms.
const T0: i64 = 1_798_761_600_000;
const HORA: i64 = 3_600_000;

struct Cenario {
    rt: Runtime,
    servidor: MockServer,
}

impl Cenario {
    fn novo() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let servidor = rt.block_on(MockServer::start());
        Cenario { rt, servidor }
    }

    fn montar(&self, m: Mock) {
        self.rt.block_on(m.mount(&self.servidor));
    }

    fn responder(&self, caminho: &str, r: ResponseTemplate) {
        self.montar(
            Mock::given(method("GET"))
                .and(path(caminho))
                .respond_with(r),
        );
    }

    fn cliente(&self, agora_ms: i64) -> ClienteBinance {
        let agora = DateTime::from_timestamp_millis(agora_ms).unwrap();
        ClienteBinance::com_base(self.servidor.uri())
            .unwrap()
            .com_relogio(move || agora)
    }

    fn pedidos(&self) -> Vec<Request> {
        self.rt
            .block_on(self.servidor.received_requests())
            .unwrap_or_default()
    }

    fn consulta(&self, i: usize) -> Vec<(String, String)> {
        let mut q: Vec<(String, String)> = self.pedidos()[i]
            .url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        q.sort();
        q
    }
}

fn json_ok(corpo: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(corpo.as_bytes().to_vec(), "application/json")
}

fn sim(base: &str, cot: &str) -> Simbolo {
    Simbolo::novo(base, cot).unwrap()
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn instante(ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(ms).unwrap()
}

/// Uma linha de kline com as 12 posições da documentação.
fn linha(aberto: i64, intervalo: i64, o: &str, h: &str, l: &str, c: &str, v: &str) -> Value {
    json!([
        aberto,
        o,
        h,
        l,
        c,
        v,
        aberto + intervalo - 1,
        "1000.00",
        42,
        "1.0",
        "100.0",
        "0"
    ])
}

/// `n` candles de 1 h a partir de `T0`, com preços distintos por posição.
fn horas(n: i64) -> Value {
    Value::Array(
        (0..n)
            .map(|i| {
                let p = 100 + i;
                linha(
                    T0 + i * HORA,
                    HORA,
                    &format!("{p}.00"),
                    &format!("{}.50", p + 1),
                    &format!("{}.25", p - 1),
                    &format!("{p}.75"),
                    "12.5",
                )
            })
            .collect(),
    )
}

fn btc() -> Simbolo {
    sim("BTC", "USDT")
}

fn h1() -> Timeframe {
    Timeframe::novo("1h").unwrap()
}

// ---------------------------------------------------------------- klines

#[test]
fn candles_descarta_o_aberto_e_pede_um_a_mais() {
    let c = Cenario::novo();
    c.responder(
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(horas(4)),
    );
    // O quarto (aberto em T0+3h) ainda está em formação.
    let candles = c
        .cliente(T0 + 3 * HORA + 30 * 60_000)
        .candles(&btc(), h1(), 3)
        .unwrap();

    assert_eq!(candles.len(), 3);
    assert!(candles.iter().all(|k| k.fechado()));
    assert_eq!(candles[0].aberto_em(), instante(T0));
    assert_eq!(candles[2].aberto_em(), instante(T0 + 2 * HORA));
    assert_eq!(candles[2].fechado_em(), instante(T0 + 3 * HORA));
    assert_eq!(candles[1].abertura(), d("101.00"));
    assert_eq!(candles[1].maxima(), d("102.50"));
    assert_eq!(candles[1].fechamento(), d("101.75"));
    assert_eq!(candles[1].volume(), d("12.5"));

    let pedidos = c.pedidos();
    assert_eq!(pedidos.len(), 1);
    assert_eq!(pedidos[0].url.path(), "/api/v3/klines");
    assert_eq!(
        c.consulta(0),
        vec![
            ("interval".to_owned(), "1h".to_owned()),
            ("limit".to_owned(), "4".to_owned()),
            ("symbol".to_owned(), "BTCUSDT".to_owned()),
        ]
    );
}

#[test]
fn candle_que_fecha_agora_conta_como_fechado() {
    let c = Cenario::novo();
    c.responder(
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(horas(4)),
    );
    let candles = c.cliente(T0 + 4 * HORA).candles(&btc(), h1(), 4).unwrap();
    assert_eq!(candles.len(), 4);

    let um_ms_antes = c
        .cliente(T0 + 4 * HORA - 1)
        .candles(&btc(), h1(), 4)
        .unwrap();
    assert_eq!(um_ms_antes.len(), 3);
}

#[test]
fn candles_devolve_so_os_ultimos_pedidos() {
    let c = Cenario::novo();
    // A corretora devolveu todos fechados: fica com os últimos `limite`.
    c.responder(
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(horas(5)),
    );
    let candles = c.cliente(T0 + 10 * HORA).candles(&btc(), h1(), 3).unwrap();
    let aberturas: Vec<_> = candles.iter().map(|k| k.aberto_em()).collect();
    assert_eq!(
        aberturas,
        vec![
            instante(T0 + 2 * HORA),
            instante(T0 + 3 * HORA),
            instante(T0 + 4 * HORA)
        ]
    );
}

#[test]
fn limite_do_pedido_respeita_o_maximo_e_zero_nao_pede() {
    let c = Cenario::novo();
    c.responder(
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(horas(2)),
    );
    let cli = c.cliente(T0 + 10 * HORA);

    assert_eq!(cli.candles(&btc(), h1(), 0).unwrap(), Vec::new());
    assert!(c.pedidos().is_empty(), "limite 0 não vai à rede");

    for (limite, pedido) in [(998, "999"), (999, "1000"), (1000, "1000"), (5000, "1000")] {
        cli.candles(&btc(), h1(), limite).unwrap();
        let ultimo = c.pedidos().len() - 1;
        let q = c.consulta(ultimo);
        assert!(
            q.contains(&("limit".to_owned(), pedido.to_owned())),
            "limite {limite}: {q:?}"
        );
    }
}

#[test]
fn intervalo_e_nome_vao_no_formato_da_binance() {
    let c = Cenario::novo();
    let quinze = 15 * 60_000;
    c.montar(
        Mock::given(method("GET"))
            .and(path("/api/v3/klines"))
            .and(query_param("symbol", "ETHBTC"))
            .and(query_param("interval", "15m"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!([linha(T0, quinze, "1", "2", "0.5", "1.5", "3")])),
            ),
    );
    let k = c
        .cliente(T0 + HORA)
        .candles(&sim("ETH", "BTC"), Timeframe::novo("15m").unwrap(), 1)
        .unwrap();
    assert_eq!(k.len(), 1);
    assert_eq!(k[0].fechado_em(), instante(T0 + quinze));
}

fn kline_invalida(corpo: Value) -> ErroBinance {
    let c = Cenario::novo();
    c.responder(
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(corpo),
    );
    c.cliente(T0 + 10 * HORA)
        .candles(&btc(), h1(), 5)
        .unwrap_err()
}

#[test]
fn kline_fora_de_ordem_ou_repetida_recusa_a_resposta() {
    let a = linha(T0, HORA, "1", "2", "0.5", "1.5", "3");
    let b = linha(T0 + HORA, HORA, "1", "2", "0.5", "1.5", "3");
    for corpo in [json!([b.clone(), a.clone()]), json!([a.clone(), a.clone()])] {
        let e = kline_invalida(corpo);
        assert!(
            matches!(&e, ErroBinance::RespostaInvalida(m) if m.contains("fora de ordem")),
            "{e:?}"
        );
    }
}

#[test]
fn kline_com_fechamento_de_outro_intervalo_recusa() {
    // Linha de 15 min numa consulta de 1 h.
    let e = kline_invalida(json!([linha(T0, 15 * 60_000, "1", "2", "0.5", "1.5", "3")]));
    assert!(
        matches!(&e, ErroBinance::RespostaInvalida(m) if m.contains("não bate")),
        "{e:?}"
    );
    // Fechamento exato em vez de `− 1 ms`.
    let mut l = linha(T0, HORA, "1", "2", "0.5", "1.5", "3");
    l[6] = json!(T0 + HORA);
    assert!(matches!(
        kline_invalida(json!([l])),
        ErroBinance::RespostaInvalida(_)
    ));
}

#[test]
fn kline_com_campo_invalido_recusa() {
    let base = linha(T0, HORA, "1", "2", "0.5", "1.5", "3");
    let mut casos = Vec::new();
    let mut preco_numero = base.clone();
    preco_numero[1] = json!(1.0);
    casos.push(preco_numero);
    let mut preco_texto_ruim = base.clone();
    preco_texto_ruim[4] = json!("um");
    casos.push(preco_texto_ruim);
    let mut abertura_texto = base.clone();
    abertura_texto[0] = json!("1798761600000");
    casos.push(abertura_texto);
    let mut volume_ausente = base.clone();
    volume_ausente[5] = Value::Null;
    casos.push(volume_ausente);
    // Máxima abaixo da mínima: o domínio recusa.
    casos.push(linha(T0, HORA, "1", "0.4", "0.5", "1", "3"));
    // Poucos campos.
    casos.push(json!([T0, "1", "2", "0.5", "1.5", "3"]));
    for l in casos {
        let e = kline_invalida(json!([l.clone()]));
        assert!(
            matches!(&e, ErroBinance::RespostaInvalida(m) if m.starts_with("kline 0")),
            "{l}: {e:?}"
        );
    }
    // Corpo que não é lista de linhas.
    assert!(matches!(
        kline_invalida(json!({"code": 0})),
        ErroBinance::RespostaInvalida(_)
    ));
}

// ---------------------------------------------------------------- erros HTTP

fn erro_de(r: ResponseTemplate) -> (ErroBinance, usize) {
    let c = Cenario::novo();
    c.responder("/api/v3/klines", r);
    let e = c.cliente(T0).candles(&btc(), h1(), 1).unwrap_err();
    (e, c.pedidos().len())
}

#[test]
fn limite_de_taxa_traz_a_espera_e_nao_repete() {
    for (status, espera, esperado) in [
        (429, Some("7"), Duration::from_secs(7)),
        (418, Some("120"), Duration::from_secs(120)),
        (429, None, Duration::from_secs(60)),
        (
            429,
            Some("Wed, 30 Dec 2026 12:00:00 GMT"),
            Duration::from_secs(60),
        ),
    ] {
        let mut r = ResponseTemplate::new(status)
            .set_body_json(json!({"code": -1003, "msg": "Too many requests"}));
        if let Some(s) = espera {
            r = r.insert_header("Retry-After", s);
        }
        let (e, pedidos) = erro_de(r);
        assert_eq!(
            e,
            ErroBinance::LimiteTaxa {
                status,
                tentar_apos: esperado
            }
        );
        assert_eq!(pedidos, 1, "nenhuma repetição automática");
        assert_eq!(
            ErroConsulta::from(e),
            ErroConsulta::LimiteTaxa {
                tentar_apos: esperado
            }
        );
    }
}

#[test]
fn erro_5xx_e_rede_sao_indisponiveis() {
    for status in [500, 502, 503, 504] {
        let (e, pedidos) = erro_de(ResponseTemplate::new(status));
        assert!(matches!(&e, ErroBinance::Indisponivel(m) if m.contains(&status.to_string())));
        assert_eq!(pedidos, 1);
        assert!(matches!(
            ErroConsulta::from(e),
            ErroConsulta::Indisponivel(_)
        ));
    }
    // Porta fechada local: falha de conexão, sem sair da máquina.
    let e = ClienteBinance::com_base("http://127.0.0.1:1")
        .unwrap()
        .candles(&btc(), h1(), 1)
        .unwrap_err();
    assert!(matches!(e, ErroBinance::Indisponivel(_)), "{e:?}");
}

#[test]
fn erro_4xx_vira_simbolo_desconhecido_ou_recusa() {
    let (e, _) = erro_de(
        ResponseTemplate::new(400).set_body_json(json!({"code": -1121, "msg": "Invalid symbol."})),
    );
    assert_eq!(
        e,
        ErroBinance::SimboloDesconhecido("Invalid symbol.".to_owned())
    );

    let (e, _) = erro_de(
        ResponseTemplate::new(400)
            .set_body_json(json!({"code": -1100, "msg": "Illegal characters found."})),
    );
    assert_eq!(
        e,
        ErroBinance::Recusada {
            status: 400,
            codigo: -1100,
            mensagem: "Illegal characters found.".to_owned()
        }
    );

    let (e, _) = erro_de(ResponseTemplate::new(403).set_body_string("<html>WAF</html>"));
    assert!(
        matches!(
            e,
            ErroBinance::Recusada {
                status: 403,
                codigo: 0,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(matches!(
        ErroConsulta::from(e),
        ErroConsulta::Indisponivel(_)
    ));
}

#[test]
fn corpo_200_que_nao_e_json_e_resposta_invalida() {
    let (e, _) = erro_de(ResponseTemplate::new(200).set_body_string("ok"));
    assert!(matches!(e, ErroBinance::RespostaInvalida(_)), "{e:?}");
}

// ---------------------------------------------------------------- exchangeInfo

fn catalogo() -> autotrade_binance::Catalogo {
    let c = Cenario::novo();
    c.responder("/api/v3/exchangeInfo", json_ok(INFO));
    let cat = c.cliente(T0).info_simbolos().unwrap();
    assert!(
        c.consulta(0).is_empty(),
        "catálogo completo vai sem parâmetros"
    );
    cat
}

fn achar<'a>(
    cat: &'a autotrade_binance::Catalogo,
    nome: &str,
) -> &'a autotrade_binance::InfoSimbolo {
    cat.simbolos.iter().find(|i| i.nome == nome).unwrap()
}

#[test]
fn catalogo_le_os_filtros_em_decimal() {
    let cat = catalogo();
    assert_eq!(cat.ignorados, vec!["ÇAFÉUSDT".to_owned()]);
    assert_eq!(cat.simbolos.len(), 13);

    let b = achar(&cat, "BTCUSDT");
    assert_eq!(b.simbolo, btc());
    assert!(b.negociavel());
    assert!(b.tipos_ordem.contains(&"MARKET".to_owned()));
    let f = &b.filtros;
    let p = f.preco.as_ref().unwrap();
    assert_eq!(
        (p.minimo, p.maximo, p.passo),
        (d("0.01"), d("1000000"), d("0.01"))
    );
    let l = f.lote.as_ref().unwrap();
    assert_eq!(
        (l.minimo, l.maximo, l.passo),
        (d("0.00001"), d("9000"), d("0.00001"))
    );
    let lm = f.lote_mercado.as_ref().unwrap();
    assert_eq!(
        (lm.minimo, lm.maximo, lm.passo),
        (d("0"), d("120.5"), d("0"))
    );
    let n = f.nocional.as_ref().unwrap();
    assert_eq!(n.minimo, d("5"));
    assert!(n.minimo_vale_a_mercado);
    assert_eq!(n.maximo, Some(d("9000000")));
    assert!(!n.maximo_vale_a_mercado);
    assert_eq!(n.minutos_preco_medio, 5);
    assert_eq!(f.min_nocional, None);
    assert_eq!(f.posicao_maxima, None);
    assert_eq!(
        f.outros_conhecidos,
        vec![
            "ICEBERG_PARTS",
            "TRAILING_DELTA",
            "PERCENT_PRICE_BY_SIDE",
            "MAX_NUM_ORDERS",
            "MAX_NUM_ALGO_ORDERS"
        ]
    );
    assert!(f.desconhecidos.is_empty());

    let e = achar(&cat, "ETHBTC");
    let mn = e.filtros.min_nocional.as_ref().unwrap();
    assert_eq!(mn.minimo, d("0.0002"));
    assert!(!mn.minimo_vale_a_mercado);
    assert_eq!(mn.maximo, None);
    assert_eq!(mn.minutos_preco_medio, 1);
    assert_eq!(e.filtros.desconhecidos, vec!["NOVO_FILTRO".to_owned()]);

    assert_eq!(
        achar(&cat, "XRPUSDT").filtros.posicao_maxima,
        Some(d("50000"))
    );
    assert!(!achar(&cat, "LUNAUSDT").negociavel());
    assert_eq!(achar(&cat, "LUNAUSDT").status, "BREAK");
    assert!(!achar(&cat, "MARGUSDT").negociavel());
}

#[test]
fn regras_sao_as_de_ordem_a_mercado() {
    let cat = catalogo();
    // LOT_SIZE 0.00001..9000 passo 0.00001 com MARKET_LOT_SIZE 0..120.5 passo 0: vale o
    // menor máximo; o passo zero do MARKET_LOT_SIZE não desliga o do LOT_SIZE.
    assert_eq!(
        achar(&cat, "BTCUSDT").regras().unwrap(),
        RegrasSimbolo {
            simbolo: btc(),
            qtd_minima: d("0.00001"),
            qtd_maxima: d("120.5"),
            passo_qtd: d("0.00001"),
            passo_preco: d("0.01"),
            nocional_minimo: d("5"),
        }
    );
    // NOTIONAL 0.0001 vale a mercado; MIN_NOTIONAL 0.0002 tem applyToMarket = false.
    assert_eq!(
        achar(&cat, "ETHBTC").regras().unwrap().nocional_minimo,
        d("0.0001")
    );
    // Sem filtro nocional: zero.
    assert_eq!(
        achar(&cat, "ADAUSDT").regras().unwrap().nocional_minimo,
        d("0")
    );
    // Sem LOT_SIZE / PRICE_FILTER: não há como validar.
    assert!(matches!(
        achar(&cat, "USDCUSDT").regras(),
        Err(ErroBinance::RespostaInvalida(m)) if m.contains("LOT_SIZE")
    ));
}

fn regras_de(filtros: Value) -> Result<RegrasSimbolo, ErroBinance> {
    info_com_filtros(filtros).unwrap().simbolos[0].regras()
}

fn preco() -> Value {
    json!({"filterType": "PRICE_FILTER", "minPrice": "0", "maxPrice": "0", "tickSize": "0.01"})
}

fn lote(tipo: &str, min: &str, max: &str, passo: &str) -> Value {
    json!({"filterType": tipo, "minQty": min, "maxQty": max, "stepSize": passo})
}

fn nocional(min: &str, vale: bool, max: &str, max_vale: bool) -> Value {
    json!({"filterType": "NOTIONAL", "minNotional": min, "applyMinToMarket": vale,
           "maxNotional": max, "applyMaxToMarket": max_vale, "avgPriceMins": 5})
}

fn min_nocional(min: &str, vale: bool) -> Value {
    json!({"filterType": "MIN_NOTIONAL", "minNotional": min, "applyToMarket": vale,
           "avgPriceMins": 5})
}

#[test]
fn lote_de_mercado_combina_com_lot_size() {
    // Maior mínimo, menor máximo, passo mais grosso.
    let r = regras_de(json!([
        preco(),
        lote("LOT_SIZE", "0.001", "100", "0.001"),
        lote("MARKET_LOT_SIZE", "0.01", "50", "0.01")
    ]))
    .unwrap();
    assert_eq!(
        (r.qtd_minima, r.qtd_maxima, r.passo_qtd),
        (d("0.01"), d("50"), d("0.01"))
    );
    let r = regras_de(json!([
        preco(),
        lote("LOT_SIZE", "0.01", "50", "0.01"),
        lote("MARKET_LOT_SIZE", "0.001", "100", "0.001")
    ]))
    .unwrap();
    assert_eq!(
        (r.qtd_minima, r.qtd_maxima, r.passo_qtd),
        (d("0.01"), d("50"), d("0.01"))
    );
    // Máximo zero de um lado não limita.
    let r = regras_de(json!([
        preco(),
        lote("LOT_SIZE", "0.01", "0", "0"),
        lote("MARKET_LOT_SIZE", "0", "70", "0.1")
    ]))
    .unwrap();
    assert_eq!(
        (r.qtd_minima, r.qtd_maxima, r.passo_qtd),
        (d("0.01"), d("70"), d("0.1"))
    );
    // Sem MARKET_LOT_SIZE, vale o LOT_SIZE.
    let r = regras_de(json!([preco(), lote("LOT_SIZE", "1", "10", "1")])).unwrap();
    assert_eq!(
        (r.qtd_minima, r.qtd_maxima, r.passo_qtd),
        (d("1"), d("10"), d("1"))
    );
    // Passos que não se dividem: recusa.
    let e = regras_de(json!([
        preco(),
        lote("LOT_SIZE", "0", "0", "0.03"),
        lote("MARKET_LOT_SIZE", "0", "0", "0.02")
    ]))
    .unwrap_err();
    assert!(
        matches!(&e, ErroBinance::RespostaInvalida(m) if m.contains("incompatíveis")),
        "{e:?}"
    );
}

#[test]
fn nocional_minimo_so_o_que_vale_a_mercado() {
    let nm = |f: Vec<Value>| {
        let mut v = vec![preco(), lote("LOT_SIZE", "0", "0", "0.01")];
        v.extend(f);
        regras_de(Value::Array(v)).unwrap().nocional_minimo
    };
    assert_eq!(nm(vec![nocional("5", true, "0", false)]), d("5"));
    assert_eq!(nm(vec![nocional("5", false, "0", false)]), d("0"));
    assert_eq!(nm(vec![min_nocional("7", true)]), d("7"));
    assert_eq!(nm(vec![min_nocional("7", false)]), d("0"));
    // Os dois valem: o maior, dos dois lados.
    assert_eq!(
        nm(vec![
            nocional("5", true, "0", false),
            min_nocional("7", true)
        ]),
        d("7")
    );
    assert_eq!(
        nm(vec![
            nocional("9", true, "0", false),
            min_nocional("7", true)
        ]),
        d("9")
    );
}

#[test]
fn bloqueio_a_mercado_e_nocional_maximo() {
    let cat = catalogo();
    assert_eq!(achar(&cat, "BTCUSDT").bloqueio_a_mercado(), None);
    for (nome, trecho) in [
        ("ETHBTC", "NOVO_FILTRO"),
        ("LUNAUSDT", "BREAK"),
        ("MARGUSDT", "spot"),
    ] {
        let m = achar(&cat, nome).bloqueio_a_mercado().unwrap();
        assert!(m.contains(trecho), "{nome}: {m}");
    }
    // Sem MARKET nos tipos.
    let c = Cenario::novo();
    let corpo = json!({"symbols": [{
        "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTC", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "orderTypes": ["LIMIT"], "filters": []
    }]});
    c.responder(
        "/api/v3/exchangeInfo",
        ResponseTemplate::new(200).set_body_json(corpo),
    );
    let i = c.cliente(T0).info_simbolos().unwrap();
    assert!(
        i.simbolos[0]
            .bloqueio_a_mercado()
            .unwrap()
            .contains("MARKET")
    );

    // Máximo nocional só com applyMaxToMarket e diferente de zero.
    let mx =
        |f: Value| info_com_filtros(json!([f])).unwrap().simbolos[0].nocional_maximo_a_mercado();
    assert_eq!(mx(nocional("5", true, "1000", true)), Some(d("1000")));
    assert_eq!(mx(nocional("5", true, "1000", false)), None);
    assert_eq!(mx(nocional("5", true, "0", true)), None);
    assert_eq!(achar(&cat, "BTCUSDT").nocional_maximo_a_mercado(), None);
}

fn info_com_filtros(filtros: Value) -> Result<autotrade_binance::Catalogo, ErroBinance> {
    let c = Cenario::novo();
    let corpo = json!({"symbols": [{
        "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTC", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "orderTypes": ["MARKET"], "filters": filtros
    }]});
    c.responder(
        "/api/v3/exchangeInfo",
        ResponseTemplate::new(200).set_body_json(corpo),
    );
    c.cliente(T0).info_simbolos()
}

#[test]
fn regras_sem_price_filter_recusa() {
    let cat = info_com_filtros(json!([
        {"filterType": "LOT_SIZE", "minQty": "1", "maxQty": "2", "stepSize": "1"}
    ]))
    .unwrap();
    assert!(matches!(
        cat.simbolos[0].regras(),
        Err(ErroBinance::RespostaInvalida(m)) if m.contains("PRICE_FILTER")
    ));
}

#[test]
fn filtro_com_valor_invalido_recusa_a_resposta() {
    for filtro in [
        json!({"filterType": "LOT_SIZE", "minQty": "-1", "maxQty": "2", "stepSize": "1"}),
        json!({"filterType": "LOT_SIZE", "minQty": 1, "maxQty": "2", "stepSize": "1"}),
        json!({"filterType": "PRICE_FILTER", "minPrice": "0", "maxPrice": "0"}),
        json!({"filterType": "MARKET_LOT_SIZE", "minQty": "0", "maxQty": "x", "stepSize": "0"}),
        json!({"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": "true",
               "maxNotional": "9", "applyMaxToMarket": false, "avgPriceMins": 5}),
        json!({"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true,
               "maxNotional": "9", "applyMaxToMarket": false, "avgPriceMins": -1}),
        json!({"filterType": "MIN_NOTIONAL", "minNotional": "5", "avgPriceMins": 5}),
        json!({"filterType": "MAX_POSITION"}),
    ] {
        let e = info_com_filtros(json!([filtro.clone()])).unwrap_err();
        assert!(
            matches!(&e, ErroBinance::RespostaInvalida(m) if m.starts_with("BTCUSDT")),
            "{filtro}: {e:?}"
        );
    }
}

#[test]
fn filtro_sem_tipo_fica_como_desconhecido() {
    let cat = info_com_filtros(json!([{"minQty": "1"}, {"filterType": "OUTRO"}])).unwrap();
    assert_eq!(
        cat.simbolos[0].filtros.desconhecidos,
        vec!["(sem filterType)".to_owned(), "OUTRO".to_owned()]
    );
}

#[test]
fn info_de_um_simbolo_confere_nome_base_e_cotacao() {
    let c = Cenario::novo();
    let um = json!({"symbols": [{
        "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTC", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "filters": [
            {"filterType": "PRICE_FILTER", "minPrice": "0.01", "maxPrice": "0", "tickSize": "0.01"},
            {"filterType": "LOT_SIZE", "minQty": "0.001", "maxQty": "100", "stepSize": "0.001"}
        ]
    }]});
    c.montar(
        Mock::given(method("GET"))
            .and(path("/api/v3/exchangeInfo"))
            .and(query_param("symbol", "BTCUSDT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(um)),
    );
    let i = c.cliente(T0).info_simbolo(&btc()).unwrap();
    assert_eq!(i.simbolo, btc());
    assert_eq!(i.regras().unwrap().passo_qtd, d("0.001"));
    assert_eq!(
        c.consulta(0),
        vec![("symbol".to_owned(), "BTCUSDT".to_owned())]
    );
}

#[test]
fn info_de_um_simbolo_acha_o_par_pelo_nome() {
    let s = |nome: &str, base: &str, passo: &str| {
        json!({
            "symbol": nome, "status": "TRADING", "baseAsset": base, "quoteAsset": "USDT",
            "isSpotTradingAllowed": true,
            "filters": [
                {"filterType": "PRICE_FILTER", "minPrice": "0", "maxPrice": "0", "tickSize": passo},
                {"filterType": "LOT_SIZE", "minQty": "0.01", "maxQty": "10", "stepSize": "0.01"}
            ]
        })
    };
    // Outro par antes do pedido: vale o de nome BTCUSDT.
    let c = Cenario::novo();
    let corpo = json!({"symbols": [s("ETHUSDT", "ETH", "0.5"), s("BTCUSDT", "BTC", "0.1")]});
    c.responder(
        "/api/v3/exchangeInfo",
        ResponseTemplate::new(200).set_body_json(corpo),
    );
    let i = c.cliente(T0).info_simbolo(&btc()).unwrap();
    assert_eq!(i.regras().unwrap().passo_preco, d("0.1"));

    // Base e cotação certas com outro nome não servem.
    let c = Cenario::novo();
    let corpo = json!({"symbols": [s("BTC_USDT", "BTC", "0.1")]});
    c.responder(
        "/api/v3/exchangeInfo",
        ResponseTemplate::new(200).set_body_json(corpo),
    );
    let e = c.cliente(T0).info_simbolo(&btc()).unwrap_err();
    assert!(
        matches!(&e, ErroBinance::RespostaInvalida(m) if m.contains("fora da resposta")),
        "{e:?}"
    );
}

#[test]
fn info_de_um_simbolo_recusa_resposta_de_outro_par() {
    let outro = json!({"symbols": [{
        "symbol": "ETHUSDT", "status": "TRADING", "baseAsset": "ETH", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "filters": []
    }]});
    // Mesmo nome colado, partes diferentes (BTCU/SDT não é BTC/USDT).
    let partes = json!({"symbols": [{
        "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTCU", "quoteAsset": "SDT",
        "isSpotTradingAllowed": true, "filters": []
    }]});
    for corpo in [outro, partes, json!({"symbols": []})] {
        let c = Cenario::novo();
        c.responder(
            "/api/v3/exchangeInfo",
            ResponseTemplate::new(200).set_body_json(corpo),
        );
        let e = c.cliente(T0).info_simbolo(&btc()).unwrap_err();
        assert!(matches!(e, ErroBinance::RespostaInvalida(_)), "{e:?}");
    }
}

#[test]
fn info_de_simbolo_inexistente_e_simbolo_desconhecido() {
    let c = Cenario::novo();
    c.responder(
        "/api/v3/exchangeInfo",
        ResponseTemplate::new(400).set_body_json(json!({"code": -1121, "msg": "Invalid symbol."})),
    );
    let e = c
        .cliente(T0)
        .info_simbolo(&sim("NADA", "USDT"))
        .unwrap_err();
    assert!(matches!(e, ErroBinance::SimboloDesconhecido(_)), "{e:?}");
}

// ---------------------------------------------------------------- seleção de pares

fn cenario_auto() -> Cenario {
    let c = Cenario::novo();
    c.responder("/api/v3/exchangeInfo", json_ok(INFO));
    c.responder("/api/v3/ticker/24hr", json_ok(TICKER));
    c
}

#[test]
fn candidatos_excluem_stable_alavancado_parado_e_so_margem() {
    let cat = catalogo();
    let mut nomes: Vec<&str> = cat
        .simbolos
        .iter()
        .filter(|i| candidato_auto(i, "USDT"))
        .map(|i| i.nome.as_str())
        .collect();
    nomes.sort_unstable();
    // UP sozinho não é token alavancado; BTCUP e ETHBEAR são.
    assert_eq!(
        nomes,
        vec![
            "ADAUSDT", "BTCUSDT", "DOGEUSDT", "ETHUSDT", "SOLUSDT", "UPUSDT", "XRPUSDT"
        ]
    );
    let btc_cot: Vec<&str> = cat
        .simbolos
        .iter()
        .filter(|i| candidato_auto(i, "BTC"))
        .map(|i| i.nome.as_str())
        .collect();
    assert_eq!(btc_cot, vec!["ETHBTC"]);
}

#[test]
fn auto_ordena_por_volume_com_empate_pelo_nome() {
    let c = cenario_auto();
    let pares = c
        .cliente(T0)
        .selecionar_pares(&Pares::Auto, "USDT", 10)
        .unwrap();
    let nomes: Vec<String> = pares.iter().map(nome_binance).collect();
    // ETH e SOL empatam em 500 (escalas diferentes): ETH vem antes pelo nome. XRP sem
    // quoteVolume conta zero; DOGE sem ticker fica de fora.
    assert_eq!(
        nomes,
        vec![
            "BTCUSDT", "ETHUSDT", "SOLUSDT", "ADAUSDT", "UPUSDT", "XRPUSDT"
        ]
    );
    let caminhos: Vec<String> = c
        .pedidos()
        .iter()
        .map(|r| r.url.path().to_owned())
        .collect();
    assert_eq!(
        caminhos,
        vec!["/api/v3/exchangeInfo", "/api/v3/ticker/24hr"]
    );
    assert!(c.consulta(1).is_empty(), "ticker sem symbols: um pedido só");
}

#[test]
fn auto_corta_em_top_n() {
    let c = cenario_auto();
    let cli = c.cliente(T0);
    let tres = cli.selecionar_pares(&Pares::Auto, "USDT", 3).unwrap();
    assert_eq!(tres, vec![btc(), sim("ETH", "USDT"), sim("SOL", "USDT")]);
    assert!(
        cli.selecionar_pares(&Pares::Auto, "USDT", 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        cli.selecionar_pares(&Pares::Auto, "BTC", 5).unwrap(),
        vec![sim("ETH", "BTC")]
    );
    assert!(
        cli.selecionar_pares(&Pares::Auto, "EUR", 5)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn auto_recusa_volume_ilegivel() {
    let c = Cenario::novo();
    c.responder("/api/v3/exchangeInfo", json_ok(INFO));
    c.responder(
        "/api/v3/ticker/24hr",
        ResponseTemplate::new(200)
            .set_body_json(json!([{"symbol": "BTCUSDT", "quoteVolume": "muito"}])),
    );
    let e = c
        .cliente(T0)
        .selecionar_pares(&Pares::Auto, "USDT", 5)
        .unwrap_err();
    assert!(
        matches!(&e, ErroBinance::RespostaInvalida(m) if m.contains("BTCUSDT")),
        "{e:?}"
    );
}

#[test]
fn auto_propaga_erro_do_ticker() {
    let c = Cenario::novo();
    c.responder("/api/v3/exchangeInfo", json_ok(INFO));
    c.responder(
        "/api/v3/ticker/24hr",
        ResponseTemplate::new(429).insert_header("Retry-After", "30"),
    );
    let e = c
        .cliente(T0)
        .selecionar_pares(&Pares::Auto, "USDT", 5)
        .unwrap_err();
    assert_eq!(
        e,
        ErroBinance::LimiteTaxa {
            status: 429,
            tentar_apos: Duration::from_secs(30)
        }
    );
    assert_eq!(c.pedidos().len(), 2);
}

#[test]
fn lista_da_configuracao_passa_sem_ir_a_rede() {
    let c = Cenario::novo();
    let lista = vec![sim("DOGE", "USDT"), btc()];
    let pares = c
        .cliente(T0)
        .selecionar_pares(&Pares::Lista(lista.clone()), "USDT", 1)
        .unwrap();
    assert_eq!(pares, lista);
    assert!(c.pedidos().is_empty());
}
