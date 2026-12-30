//! R6.D3: `Exchange` para a Binance Spot contra um `wiremock` local. Chaves sintéticas; nenhum
//! teste chama a Binance.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use autotrade_binance::{ClienteBinance, VALIDADE_INFO};
use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{
    Ambiente, ClientOrderId, Credenciais, DateTime, Decimal, LadoOrdem, Mercado, Simbolo, TipoOrdem,
};
use autotrade_exchange::{Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, Exchange, PedidoOrdem};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CONTA: &str = "conta-teste";
/// 2027-01-01T00:00:00Z em ms.
const T0: i64 = 1_798_761_600_000;

struct Cenario {
    rt: Runtime,
    servidor: MockServer,
    agora: Arc<AtomicI64>,
}

impl Cenario {
    /// Servidor com relógio (`serverTime` = relógio local) e sem `exchangeInfo`.
    fn vazio() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let servidor = rt.block_on(MockServer::start());
        let c = Cenario {
            rt,
            servidor,
            agora: Arc::new(AtomicI64::new(T0)),
        };
        c.responder("GET", "/api/v3/time", ok(json!({ "serverTime": T0 })));
        c
    }

    /// Com o `exchangeInfo` de BTCUSDT dado e `avgPrice` 90000.
    fn com_info(info: Value) -> Self {
        let c = Cenario::vazio();
        c.responder("GET", "/api/v3/exchangeInfo", ok(info));
        c.responder(
            "GET",
            "/api/v3/avgPrice",
            ok(json!({"mins": 5, "price": "90000.00", "closeTime": T0})),
        );
        c
    }

    fn novo() -> Self {
        Cenario::com_info(info_btc(filtros_btc()))
    }

    fn responder(&self, metodo: &str, caminho: &str, r: ResponseTemplate) {
        self.rt.block_on(
            Mock::given(method(metodo))
                .and(path(caminho))
                .respond_with(r)
                .mount(&self.servidor),
        );
    }

    fn avancar(&self, ms: i64) {
        self.agora.fetch_add(ms, Ordering::SeqCst);
    }

    fn sem_credenciais(&self) -> ClienteBinance {
        let agora = Arc::clone(&self.agora);
        ClienteBinance::com_base(self.servidor.uri())
            .unwrap()
            .com_relogio(move || {
                DateTime::from_timestamp_millis(agora.load(Ordering::SeqCst)).unwrap()
            })
    }

    fn cliente(&self) -> ClienteBinance {
        let cred = Credenciais::de_variaveis(|k| {
            Some(match k {
                "BINANCE_API_KEY" => "chave-falsa-de-teste".to_owned(),
                "BINANCE_API_SECRET" => "segredo-falso-de-teste".to_owned(),
                _ => return None,
            })
        })
        .unwrap();
        self.sem_credenciais().com_credenciais(cred, CONTA)
    }

    fn pedidos(&self) -> Vec<Request> {
        self.rt
            .block_on(self.servidor.received_requests())
            .unwrap_or_default()
    }

    fn pedidos_em(&self, caminho: &str) -> Vec<Request> {
        self.pedidos()
            .into_iter()
            .filter(|r| r.url.path() == caminho)
            .collect()
    }

    fn query(&self, caminho: &str, i: usize) -> String {
        self.pedidos_em(caminho)[i]
            .url
            .query()
            .unwrap_or_default()
            .to_owned()
    }
}

fn ok(v: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(v)
}

fn erro(status: u16, codigo: i64, msg: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({"code": codigo, "msg": msg}))
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn cid() -> ClientOrderId {
    ClientOrderId::novo("e-abc-1").unwrap()
}

fn pedido(qtd: &str) -> PedidoOrdem {
    PedidoOrdem {
        client_order_id: cid(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d(qtd),
        reduzir_apenas: false,
    }
}

/// LOT_SIZE 0.0001..9000 passo 0.00001; MARKET_LOT_SIZE até 120.5; NOTIONAL mínimo 5 a
/// mercado, máximo 1000000 sem valer a mercado.
fn filtros_btc() -> Value {
    json!([
        {"filterType": "PRICE_FILTER", "minPrice": "0.01", "maxPrice": "1000000", "tickSize": "0.01"},
        {"filterType": "LOT_SIZE", "minQty": "0.0001", "maxQty": "9000", "stepSize": "0.00001"},
        {"filterType": "MARKET_LOT_SIZE", "minQty": "0", "maxQty": "120.5", "stepSize": "0"},
        {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true,
         "maxNotional": "1000000", "applyMaxToMarket": false, "avgPriceMins": 5},
        {"filterType": "MAX_NUM_ORDERS", "maxNumOrders": 200}
    ])
}

fn info_btc(filtros: Value) -> Value {
    info_com("TRADING", json!(["LIMIT", "MARKET"]), filtros)
}

fn info_com(status: &str, tipos: Value, filtros: Value) -> Value {
    json!({"symbols": [{
        "symbol": "BTCUSDT", "status": status, "baseAsset": "BTC", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "orderTypes": tipos, "filters": filtros
    }]})
}

fn full(qtd: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "orderId": 28, "orderListId": -1, "clientOrderId": "e-abc-1",
        "transactTime": T0 + 15, "price": "0", "origQty": qtd, "executedQty": qtd,
        "status": "FILLED", "type": "MARKET", "side": "BUY",
        "fills": [{"price": "90000.00", "qty": qtd, "commission": "0",
                   "commissionAsset": "BNB", "tradeId": 501}]
    })
}

fn nao_enviada(e: &ErroEnvio, trecho: &str) -> bool {
    matches!(e, ErroEnvio::Rejeitada { codigo: 0, motivo }
        if motivo.starts_with("não enviada") && motivo.contains(trecho))
}

// ---------------------------------------------------------------- filtros antes do envio

#[test]
fn quantidade_fora_das_regras_nao_e_enviada_nem_arredondada() {
    for (qtd, trecho) in [
        ("0.0012345", "passo"),
        ("0.00005", "mínimo"),
        ("200", "máximo"),
        ("120.50001", "máximo"),
    ] {
        let c = Cenario::novo();
        let e = c.cliente().criar_ordem(&pedido(qtd)).unwrap_err();
        assert!(nao_enviada(&e, trecho), "{qtd}: {e:?}");
        assert!(c.pedidos_em("/api/v3/order").is_empty(), "{qtd}");
    }
}

#[test]
fn nocional_a_mercado_e_conferido_pelo_preco_medio() {
    // 0.00005 não passa no mínimo de lote; com mínimo 0.00001 e preço médio 90000,
    // 0.00005 × 90000 = 4.5 < 5.
    let filtros = json!([
        {"filterType": "PRICE_FILTER", "minPrice": "0", "maxPrice": "0", "tickSize": "0.01"},
        {"filterType": "LOT_SIZE", "minQty": "0.00001", "maxQty": "9000", "stepSize": "0.00001"},
        {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true,
         "maxNotional": "100", "applyMaxToMarket": true, "avgPriceMins": 5}
    ]);
    for (qtd, trecho) in [
        ("0.00005", "abaixo do mínimo"),
        ("0.00112", "acima do máximo"),
    ] {
        let c = Cenario::com_info(info_btc(filtros.clone()));
        let e = c.cliente().criar_ordem(&pedido(qtd)).unwrap_err();
        assert!(nao_enviada(&e, trecho), "{qtd}: {e:?}");
        assert_eq!(c.pedidos_em("/api/v3/avgPrice").len(), 1);
        assert_eq!(c.query("/api/v3/avgPrice", 0), "symbol=BTCUSDT");
        assert!(c.pedidos_em("/api/v3/order").is_empty());
    }
    // Dentro dos dois limites: vai.
    let c = Cenario::com_info(info_btc(filtros));
    c.responder("POST", "/api/v3/order", ok(full("0.00100")));
    c.cliente().criar_ordem(&pedido("0.001")).unwrap();
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 1);
}

#[test]
fn sem_filtro_nocional_a_mercado_nao_consulta_o_preco() {
    let filtros = json!([
        {"filterType": "PRICE_FILTER", "minPrice": "0", "maxPrice": "0", "tickSize": "0.01"},
        {"filterType": "LOT_SIZE", "minQty": "0.00001", "maxQty": "9000", "stepSize": "0.00001"},
        {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": false,
         "maxNotional": "100", "applyMaxToMarket": false, "avgPriceMins": 5}
    ]);
    let c = Cenario::com_info(info_btc(filtros));
    c.responder("POST", "/api/v3/order", ok(full("0.00001")));
    c.cliente().criar_ordem(&pedido("0.00001")).unwrap();
    assert!(c.pedidos_em("/api/v3/avgPrice").is_empty());
}

#[test]
fn par_bloqueado_nao_recebe_ordem() {
    let mut desconhecido = filtros_btc();
    desconhecido
        .as_array_mut()
        .unwrap()
        .push(json!({"filterType": "FILTRO_NOVO_DA_BINANCE", "x": "1"}));
    for (info, trecho) in [
        (info_btc(desconhecido), "FILTRO_NOVO_DA_BINANCE"),
        (info_com("BREAK", json!(["MARKET"]), filtros_btc()), "BREAK"),
        (
            info_com("TRADING", json!(["LIMIT"]), filtros_btc()),
            "MARKET",
        ),
    ] {
        let c = Cenario::com_info(info);
        let e = c.cliente().criar_ordem(&pedido("0.001")).unwrap_err();
        assert!(nao_enviada(&e, trecho), "{e:?}");
        assert!(c.pedidos_em("/api/v3/order").is_empty());
        assert!(c.pedidos_em("/api/v3/avgPrice").is_empty());
    }
}

#[test]
fn leitura_das_regras_que_falha_nao_envia() {
    let c = Cenario::vazio();
    c.responder(
        "GET",
        "/api/v3/exchangeInfo",
        erro(429, -1003, "Too many requests").insert_header("Retry-After", "12"),
    );
    assert_eq!(
        c.cliente().criar_ordem(&pedido("0.001")).unwrap_err(),
        ErroEnvio::LimiteTaxa {
            tentar_apos: Duration::from_secs(12)
        }
    );
    for r in [
        ResponseTemplate::new(503),
        erro(400, -1121, "Invalid symbol."),
    ] {
        let c = Cenario::vazio();
        c.responder("GET", "/api/v3/exchangeInfo", r);
        let e = c.cliente().criar_ordem(&pedido("0.001")).unwrap_err();
        assert!(nao_enviada(&e, "exchangeInfo"), "{e:?}");
        assert!(c.pedidos_em("/api/v3/order").is_empty());
    }
    let c = Cenario::vazio();
    c.responder("GET", "/api/v3/exchangeInfo", ok(info_btc(filtros_btc())));
    c.responder("GET", "/api/v3/avgPrice", ResponseTemplate::new(503));
    let e = c.cliente().criar_ordem(&pedido("0.001")).unwrap_err();
    assert!(nao_enviada(&e, "avgPrice"), "{e:?}");
    assert!(c.pedidos_em("/api/v3/order").is_empty());
}

#[test]
fn sem_credenciais_nada_vai_a_rede() {
    let c = Cenario::novo();
    let e = c
        .sem_credenciais()
        .criar_ordem(&pedido("0.001"))
        .unwrap_err();
    assert!(nao_enviada(&e, "sem credenciais"), "{e:?}");
    let mut futuros = pedido("0.001");
    futuros.mercado = Mercado::Futuros;
    assert!(nao_enviada(
        &c.cliente().criar_ordem(&futuros).unwrap_err(),
        "futuros"
    ));
    assert!(c.pedidos().is_empty());
}

#[test]
fn quantidade_quantizada_passa_e_vai_como_esta() {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", ok(full("0.00123")));
    let cli = c.cliente();
    let regras = cli.regras_simbolo(&btc()).unwrap();
    let q = regras.quantizar_qtd(d("0.0012345")).unwrap();
    assert_eq!(q, d("0.00123"));
    let r = cli.criar_ordem(&pedido("0.00123")).unwrap();
    assert_eq!(r.ordem.qtd, d("0.00123"));
    assert!(c.query("/api/v3/order", 0).contains("&quantity=0.00123&"));
    // As regras foram lidas uma vez só (cache).
    assert_eq!(c.pedidos_em("/api/v3/exchangeInfo").len(), 1);
}

#[test]
fn rejeicao_por_filtro_na_binance_e_rejeitada() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/api/v3/order",
        erro(400, -2010, "Filter failure: MAX_POSITION"),
    );
    let e = c.cliente().criar_ordem(&pedido("0.001")).unwrap_err();
    assert_eq!(
        e,
        ErroEnvio::Rejeitada {
            codigo: -2010,
            motivo: "Filter failure: MAX_POSITION".to_owned()
        }
    );
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 1);
}

#[test]
fn regras_ficam_em_cache_ate_vencer() {
    let c = Cenario::novo();
    let cli = c.cliente();
    cli.regras_simbolo(&btc()).unwrap();
    c.avancar(VALIDADE_INFO.num_milliseconds() - 1);
    cli.clone().regras_simbolo(&btc()).unwrap();
    assert_eq!(c.pedidos_em("/api/v3/exchangeInfo").len(), 1);
    c.avancar(1);
    cli.regras_simbolo(&btc()).unwrap();
    assert_eq!(c.pedidos_em("/api/v3/exchangeInfo").len(), 2);
    assert_eq!(c.query("/api/v3/exchangeInfo", 1), "symbol=BTCUSDT");
}

#[test]
fn regras_e_candles_da_interface_mapeiam_o_simbolo_desconhecido() {
    let c = Cenario::vazio();
    c.responder(
        "GET",
        "/api/v3/exchangeInfo",
        erro(400, -1121, "Invalid symbol."),
    );
    c.responder("GET", "/api/v3/klines", erro(400, -1121, "Invalid symbol."));
    let cli = c.cliente();
    assert_eq!(
        cli.regras_simbolo(&btc()),
        Err(ErroConsulta::SimboloDesconhecido(btc()))
    );
    assert_eq!(
        Exchange::candles(&cli, &btc(), Timeframe::novo("1h").unwrap(), 2),
        Err(ErroConsulta::SimboloDesconhecido(btc()))
    );
}

// ---------------------------------------------------------------- negócios

fn negocio(id: i64, order_id: i64, compra: bool, qtd: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "id": id, "orderId": order_id, "orderListId": -1,
        "price": "90000.00", "qty": qtd, "quoteQty": "9.00", "commission": "0.00000010",
        "commissionAsset": "BTC", "time": T0 + id, "isBuyer": compra, "isMaker": false,
        "isBestMatch": true
    })
}

fn ordem_por_id(order_id: i64, cid: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "orderId": order_id, "orderListId": -1, "clientOrderId": cid,
        "price": "0", "origQty": "0.001", "executedQty": "0.001", "status": "FILLED",
        "type": "MARKET", "side": "BUY", "time": T0, "updateTime": T0
    })
}

#[test]
fn negocios_desde_o_inicio_com_o_client_order_id_de_cada_ordem() {
    let c = Cenario::novo();
    // Fora de ordem de propósito: a resposta volta ordenada por id.
    c.responder(
        "GET",
        "/api/v3/myTrades",
        ok(json!([
            negocio(502, 28, true, "0.0004"),
            negocio(501, 28, true, "0.0006"),
            negocio(503, 29, false, "0.001")
        ])),
    );
    c.rt.block_on(
        Mock::given(method("GET"))
            .and(path("/api/v3/order"))
            .and(wiremock::matchers::query_param("orderId", "28"))
            .respond_with(ok(ordem_por_id(28, "e-abc-1")))
            .mount(&c.servidor),
    );
    c.rt.block_on(
        Mock::given(method("GET"))
            .and(path("/api/v3/order"))
            .and(wiremock::matchers::query_param("orderId", "29"))
            .respond_with(ok(json!({
                "symbol": "BTCUSDT", "orderId": 29, "clientOrderId": "web_manual_1",
                "origQty": "0.001", "executedQty": "0.001", "status": "FILLED",
                "type": "MARKET", "side": "SELL"
            })))
            .mount(&c.servidor),
    );
    let cli = c.cliente();
    let f = cli.negocios(&btc(), &Cursor::Inicio).unwrap();

    let q = c.query("/api/v3/myTrades", 0);
    assert!(
        q.starts_with("symbol=BTCUSDT&fromId=0&limit=1000&recvWindow="),
        "{q}"
    );
    let ids: Vec<&str> = f.iter().map(|x| x.id_negocio.as_str()).collect();
    assert_eq!(ids, vec!["501", "502", "503"]);
    assert_eq!(f[0].client_order_id, cid());
    assert_eq!(f[0].id_ordem, "28");
    assert_eq!(f[0].lado, LadoOrdem::Compra);
    assert_eq!(f[0].qtd, d("0.0006"));
    assert_eq!(f[0].comissao, d("0.0000001"));
    assert_eq!(f[0].ativo_comissao, "BTC");
    assert_eq!(f[0].em, DateTime::from_timestamp_millis(T0 + 501).unwrap());
    assert_eq!(
        (f[0].ambiente, f[0].conta.as_str()),
        (Ambiente::Demo, CONTA)
    );
    assert_eq!(f[2].client_order_id.como_str(), "web_manual_1");
    assert_eq!(f[2].lado, LadoOrdem::Venda);
    // Uma consulta por ordem, não por negócio.
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 2);

    // De novo: os ids já estão em cache.
    cli.negocios(&btc(), &Cursor::Inicio).unwrap();
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 2);
}

#[test]
fn negocios_depois_do_cursor() {
    let c = Cenario::novo();
    // A resposta ainda traz o próprio 501 (o fromId é inclusivo): fica de fora.
    c.responder(
        "GET",
        "/api/v3/myTrades",
        ok(json!([
            negocio(501, 28, true, "0.0006"),
            negocio(502, 28, true, "0.0004")
        ])),
    );
    c.responder("GET", "/api/v3/order", ok(ordem_por_id(28, "e-abc-1")));
    let f = c
        .cliente()
        .negocios(&btc(), &Cursor::AposNegocio("501".to_owned()))
        .unwrap();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].id_negocio, "502");
    assert!(c.query("/api/v3/myTrades", 0).contains("&fromId=502&"));
}

#[test]
fn negocios_com_cursor_invalido_nao_vao_a_rede() {
    let c = Cenario::novo();
    for id in ["abc", "-1", ""] {
        assert_eq!(
            c.cliente()
                .negocios(&btc(), &Cursor::AposNegocio(id.to_owned())),
            Err(ErroConsulta::CursorInvalido(id.to_owned()))
        );
    }
    assert!(c.pedidos().is_empty());
}

#[test]
fn negocios_usam_o_id_da_ordem_criada_sem_consultar() {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", ok(full("0.001")));
    c.responder(
        "GET",
        "/api/v3/myTrades",
        ok(json!([negocio(501, 28, true, "0.001")])),
    );
    let cli = c.cliente();
    cli.criar_ordem(&pedido("0.001")).unwrap();
    let f = cli.negocios(&btc(), &Cursor::Inicio).unwrap();
    assert_eq!(f[0].client_order_id, cid());
    assert!(
        c.pedidos_em("/api/v3/order")
            .iter()
            .all(|r| r.method.as_str() == "POST")
    );
}

#[test]
fn negocios_inconsistentes_sao_inconclusivos() {
    let casos = [
        json!([
            negocio(501, 28, true, "0.001"),
            negocio(501, 28, true, "0.001")
        ]),
        json!([com(
            negocio(501, 28, true, "0.001"),
            "symbol",
            json!("ETHUSDT")
        )]),
        json!([com(negocio(501, 28, true, "0.001"), "qty", json!("0"))]),
        json!([com(negocio(501, 28, true, "0.001"), "price", json!("x"))]),
        json!([com(negocio(501, 99, true, "0.001"), "orderId", json!(99))]),
    ];
    for corpo in casos {
        let c = Cenario::novo();
        c.responder("GET", "/api/v3/myTrades", ok(corpo.clone()));
        // A consulta pelo orderId devolve outra ordem.
        c.responder("GET", "/api/v3/order", ok(ordem_por_id(28, "e-abc-1")));
        let r = c.cliente().negocios(&btc(), &Cursor::Inicio);
        assert!(
            matches!(r, Err(ErroConsulta::Indisponivel(_))),
            "{corpo}: {r:?}"
        );
    }
    let c = Cenario::novo();
    c.responder("GET", "/api/v3/myTrades", ResponseTemplate::new(503));
    assert!(matches!(
        c.cliente().negocios(&btc(), &Cursor::Inicio),
        Err(ErroConsulta::Indisponivel(_))
    ));
}

fn com(mut v: Value, campo: &str, valor: Value) -> Value {
    v[campo] = valor;
    v
}

// ---------------------------------------------------------------- ordens abertas e saldos

fn aberta(cid: &str, tipo: &str, status: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "orderId": 40, "orderListId": -1, "clientOrderId": cid,
        "price": "0", "origQty": "0.002", "executedQty": "0.0005", "status": status,
        "type": tipo, "side": "BUY", "time": T0, "updateTime": T0, "isWorking": true
    })
}

#[test]
fn ordens_abertas_do_simbolo() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/openOrders",
        ok(json!([aberta("lat1-abc", "MARKET", "PARTIALLY_FILLED")])),
    );
    let o = c.cliente().ordens_abertas(&btc()).unwrap();
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].client_order_id.como_str(), "lat1-abc");
    assert_eq!(o[0].estado, EstadoRemoto::Parcial);
    assert_eq!(o[0].qtd_executada, d("0.0005"));
    assert!(
        c.query("/api/v3/openOrders", 0)
            .starts_with("symbol=BTCUSDT&recvWindow=")
    );

    let c = Cenario::novo();
    c.responder("GET", "/api/v3/openOrders", ok(json!([])));
    assert!(c.cliente().ordens_abertas(&btc()).unwrap().is_empty());
}

#[test]
fn ordem_aberta_que_o_robo_nao_entende_nao_some() {
    for corpo in [
        json!([
            aberta("lat1-abc", "MARKET", "NEW"),
            aberta("manual", "LIMIT", "NEW")
        ]),
        json!([aberta("lat1-abc", "MARKET", "FILLED")]),
        json!([aberta("id com espaço", "MARKET", "NEW")]),
    ] {
        let c = Cenario::novo();
        c.responder("GET", "/api/v3/openOrders", ok(corpo.clone()));
        let r = c.cliente().ordens_abertas(&btc());
        assert!(
            matches!(r, Err(ErroConsulta::Indisponivel(_))),
            "{corpo}: {r:?}"
        );
    }
}

#[test]
fn ordens_abertas_da_conta_trazem_a_manual_de_qualquer_tipo_com_preco() {
    let c = Cenario::novo();
    let manual = com(
        com(aberta("web_a1b2", "LIMIT", "NEW"), "price", json!("120.50")),
        "side",
        json!("SELL"),
    );
    c.responder(
        "GET",
        "/api/v3/openOrders",
        ok(json!([aberta("lat1-abc", "MARKET", "NEW"), manual])),
    );
    let o = c.cliente().ordens_abertas_da_conta(&btc()).unwrap();
    assert_eq!(o.len(), 2, "{o:?}");
    assert_eq!(
        (
            o[0].client_order_id.as_str(),
            o[0].tipo.as_str(),
            o[0].preco
        ),
        ("lat1-abc", "MARKET", None)
    );
    assert_eq!(
        (o[1].client_order_id.as_str(), o[1].tipo.as_str()),
        ("web_a1b2", "LIMIT")
    );
    assert_eq!(
        (o[1].lado, o[1].qtd, o[1].preco),
        (LadoOrdem::Venda, d("0.002"), Some(d("120.50")))
    );
    assert!(
        c.query("/api/v3/openOrders", 0)
            .starts_with("symbol=BTCUSDT&recvWindow=")
    );

    // client id fora do padrão do robô também entra; símbolo, lado ou número errado é erro
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/openOrders",
        ok(json!([aberta("id com espaço", "LIMIT", "NEW")])),
    );
    assert_eq!(
        c.cliente().ordens_abertas_da_conta(&btc()).unwrap().len(),
        1
    );
    for ruim in [
        com(aberta("web_1", "LIMIT", "NEW"), "symbol", json!("ETHUSDT")),
        com(aberta("web_1", "LIMIT", "NEW"), "side", json!("HOLD")),
        com(aberta("web_1", "LIMIT", "NEW"), "price", json!("-1")),
    ] {
        let c = Cenario::novo();
        c.responder("GET", "/api/v3/openOrders", ok(json!([ruim.clone()])));
        let r = c.cliente().ordens_abertas_da_conta(&btc());
        assert!(
            matches!(r, Err(ErroConsulta::Indisponivel(_))),
            "{ruim}: {r:?}"
        );
    }
}

#[test]
fn saldos_da_conta() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/account",
        ok(json!({
            "makerCommission": 10, "canTrade": true, "accountType": "SPOT",
            "balances": [
                {"asset": "BTC", "free": "0.00150000", "locked": "0.00000000"},
                {"asset": "USDT", "free": "812.50000000", "locked": "100.00000000"}
            ],
            "permissions": ["SPOT"], "uid": 1
        })),
    );
    let s = c.cliente().saldos().unwrap();
    assert_eq!(s.len(), 2);
    assert_eq!(
        (s[1].ativo.as_str(), s[1].livre, s[1].bloqueado),
        ("USDT", d("812.5"), d("100"))
    );
    assert!(
        c.query("/api/v3/account", 0)
            .starts_with("omitZeroBalances=true&recvWindow=")
    );

    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/account",
        ok(json!({"balances": [{"asset": "BTC", "free": "-1", "locked": "0"}]})),
    );
    assert!(matches!(
        c.cliente().saldos(),
        Err(ErroConsulta::Indisponivel(_))
    ));
}

#[test]
fn preco_vem_do_ticker_e_e_conferido() {
    let c = Cenario::vazio();
    c.rt.block_on(
        Mock::given(method("GET"))
            .and(path("/api/v3/ticker/price"))
            .and(query_param("symbol", "BTCUSDT"))
            .respond_with(ok(json!({"symbol": "BTCUSDT", "price": "4.00000200"})))
            .mount(&c.servidor),
    );
    assert_eq!(c.cliente().preco(&btc()).unwrap(), d("4.00000200"));
    let p = c.pedidos_em("/api/v3/ticker/price");
    assert_eq!(p.len(), 1);
    // pedido público: sem chave nem assinatura
    assert!(p[0].headers.get("X-MBX-APIKEY").is_none());
    assert!(!p[0].url.query().unwrap_or("").contains("signature"));

    for corpo in [
        json!({"symbol": "ETHUSDT", "price": "4.0"}),
        json!({"symbol": "BTCUSDT", "price": "0"}),
        json!({"symbol": "BTCUSDT", "price": "-1"}),
        json!({"symbol": "BTCUSDT", "price": "abc"}),
        json!({"symbol": "BTCUSDT"}),
    ] {
        let c = Cenario::vazio();
        c.responder("GET", "/api/v3/ticker/price", ok(corpo.clone()));
        assert!(
            matches!(
                c.cliente().preco(&btc()),
                Err(ErroConsulta::Indisponivel(_))
            ),
            "{corpo}"
        );
    }
    let c = Cenario::vazio();
    c.responder(
        "GET",
        "/api/v3/ticker/price",
        erro(400, -1121, "Invalid symbol."),
    );
    assert_eq!(
        c.cliente().preco(&btc()).unwrap_err(),
        ErroConsulta::SimboloDesconhecido(btc())
    );
}
