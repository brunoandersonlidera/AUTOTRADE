//! R8.D4: cliente de futuros USDⓈ-M contra `wiremock` local. Chaves e respostas sintéticas;
//! nenhum teste chama a Binance. Os formatos das respostas são os que o adaptador supõe e
//! estão a conferir na documentação oficial (entrega R8.D4).
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use autotrade_binance::{ClienteFuturos, VENUE_FUTUROS};
use autotrade_dominio::config::{ConfigBinance, Timeframe};
use autotrade_dominio::{
    Ambiente, ClientOrderId, Credenciais, DateTime, Decimal, LadoOrdem, Mercado, Simbolo, TipoOrdem,
};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, Exchange, PedidoOrdem, PreparoFuturos,
};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CHAVE: &str = "chave-falsa-de-teste";
const SEGREDO: &str = "segredo-falso-de-teste";
const CONTA: &str = "conta-teste";
/// 2027-01-01T00:00:00Z em ms.
const T0: i64 = 1_798_761_600_000;

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap()
}

struct Cenario {
    rt: Runtime,
    servidor: MockServer,
    agora: Arc<AtomicI64>,
}

impl Cenario {
    /// Relógio local em `T0 − 2500 ms`; `/fapi/v1/time` responde `T0`; contrato BTCUSDT
    /// perpétuo e marcação 50000.
    fn novo() -> Self {
        Cenario::com_contrato(contrato())
    }

    fn com_contrato(contrato: Value) -> Self {
        let rt = runtime();
        let servidor = rt.block_on(MockServer::start());
        let c = Cenario {
            rt,
            servidor,
            agora: Arc::new(AtomicI64::new(T0 - 2500)),
        };
        c.responder("GET", "/fapi/v1/time", ok(json!({ "serverTime": T0 })));
        c.responder("GET", "/fapi/v1/exchangeInfo", ok(info(contrato)));
        c.responder("GET", "/fapi/v1/premiumIndex", ok(marcacao("50000")));
        c
    }

    fn responder(&self, metodo: &str, caminho: &str, r: ResponseTemplate) {
        self.rt.block_on(
            Mock::given(method(metodo))
                .and(path(caminho))
                .respond_with(r)
                .mount(&self.servidor),
        );
    }

    /// Resposta só para o pedido com o parâmetro dado; tem prioridade sobre [`Cenario::responder`].
    fn responder_se(&self, metodo: &str, caminho: &str, (k, v): (&str, &str), r: ResponseTemplate) {
        self.rt.block_on(
            Mock::given(method(metodo))
                .and(path(caminho))
                .and(query_param(k, v))
                .respond_with(r)
                .with_priority(1)
                .mount(&self.servidor),
        );
    }

    fn sem_credenciais(&self) -> ClienteFuturos {
        let agora = Arc::clone(&self.agora);
        ClienteFuturos::com_base(self.servidor.uri())
            .unwrap()
            .com_relogio(move || {
                DateTime::from_timestamp_millis(agora.load(Ordering::SeqCst)).unwrap()
            })
    }

    fn cliente(&self) -> ClienteFuturos {
        self.sem_credenciais().com_credenciais(credenciais(), CONTA)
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

    /// Parâmetros do único pedido feito ao caminho com o método dado.
    fn unico(&self, metodo: &str, caminho: &str) -> HashMap<String, String> {
        let p: Vec<Request> = self
            .pedidos_em(caminho)
            .into_iter()
            .filter(|r| r.method.as_str() == metodo)
            .collect();
        assert_eq!(p.len(), 1, "{metodo} {caminho}: {} pedidos", p.len());
        parametros(&p[0])
    }
}

fn parametros(r: &Request) -> HashMap<String, String> {
    r.url
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn ok(v: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(v)
}

fn erro(status: u16, codigo: i64, msg: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({ "code": codigo, "msg": msg }))
}

fn credenciais() -> Credenciais {
    Credenciais::de_variaveis(|k| {
        Some(match k {
            "BINANCE_API_KEY" => CHAVE.to_owned(),
            "BINANCE_API_SECRET" => SEGREDO.to_owned(),
            _ => return None,
        })
    })
    .unwrap()
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn cid() -> ClientOrderId {
    ClientOrderId::novo("e-fut-1").unwrap()
}

fn cid_stop() -> ClientOrderId {
    ClientOrderId::novo("s-fut-1").unwrap()
}

fn contrato() -> Value {
    json!({
        "symbol": "BTCUSDT",
        "pair": "BTCUSDT",
        "contractType": "PERPETUAL",
        "status": "TRADING",
        "baseAsset": "BTC",
        "quoteAsset": "USDT",
        "marginAsset": "USDT",
        "orderTypes": ["LIMIT", "MARKET", "STOP", "STOP_MARKET", "TAKE_PROFIT",
                       "TAKE_PROFIT_MARKET", "TRAILING_STOP_MARKET"],
        "filters": [
            {"filterType": "PRICE_FILTER", "minPrice": "556.80", "maxPrice": "4529764",
             "tickSize": "0.10"},
            {"filterType": "LOT_SIZE", "minQty": "0.001", "maxQty": "1000",
             "stepSize": "0.001"},
            {"filterType": "MARKET_LOT_SIZE", "minQty": "0.001", "maxQty": "120",
             "stepSize": "0.001"},
            {"filterType": "MAX_NUM_ORDERS", "limit": 200},
            {"filterType": "MAX_NUM_ALGO_ORDERS", "limit": 10},
            {"filterType": "MIN_NOTIONAL", "notional": "100"},
            {"filterType": "PERCENT_PRICE", "multiplierUp": "1.0500",
             "multiplierDown": "0.9500", "multiplierDecimal": "4"}
        ]
    })
}

fn info(c: Value) -> Value {
    json!({ "timezone": "UTC", "symbols": [c] })
}

fn marcacao(preco: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "markPrice": preco, "indexPrice": preco,
        "lastFundingRate": "0.00010000", "nextFundingTime": T0, "time": T0
    })
}

/// Ordem como a resposta `RESULT` e as consultas a descrevem.
fn ordem(cid: &str, tipo: &str, status: &str, qtd: &str, executada: &str) -> Value {
    json!({
        "orderId": 4242,
        "symbol": "BTCUSDT",
        "status": status,
        "clientOrderId": cid,
        "price": "0",
        "avgPrice": "50000",
        "origQty": qtd,
        "executedQty": executada,
        "cumQuote": "0",
        "timeInForce": "GTC",
        "type": tipo,
        "origType": tipo,
        "reduceOnly": false,
        "closePosition": false,
        "side": "BUY",
        "positionSide": "BOTH",
        "stopPrice": "0",
        "workingType": "CONTRACT_PRICE",
        "priceProtect": false,
        "updateTime": T0
    })
}

fn com(mut v: Value, campos: Value) -> Value {
    for (k, x) in campos.as_object().unwrap() {
        v[k] = x.clone();
    }
    v
}

fn stop_aberto() -> Value {
    com(
        ordem("s-fut-1", "STOP_MARKET", "NEW", "0.010", "0"),
        json!({ "side": "SELL", "reduceOnly": true, "stopPrice": "48500.0",
                "workingType": "MARK_PRICE" }),
    )
}

fn negocio(id: i64, ordem: i64, qtd: &str, preco: &str, pnl: &str) -> Value {
    json!({
        "buyer": true, "commission": "0.2", "commissionAsset": "USDT", "id": id,
        "maker": false, "orderId": ordem, "price": preco, "qty": qtd, "quoteQty": "0",
        "realizedPnl": pnl, "side": "BUY", "positionSide": "BOTH", "symbol": "BTCUSDT",
        "time": T0 + id
    })
}

fn pedido() -> PedidoOrdem {
    PedidoOrdem {
        client_order_id: cid(),
        mercado: Mercado::Futuros,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.010"),
        reduzir_apenas: false,
    }
}

fn pedido_stop() -> PedidoOrdem {
    PedidoOrdem {
        client_order_id: cid_stop(),
        lado: LadoOrdem::Venda,
        tipo: TipoOrdem::StopMercado {
            disparo: d("48500.0"),
        },
        reduzir_apenas: true,
        ..pedido()
    }
}

fn nao_enviada(r: Result<impl std::fmt::Debug, ErroEnvio>) -> String {
    match r {
        Err(ErroEnvio::Rejeitada { codigo: 0, motivo }) if motivo.starts_with("não enviada") => {
            motivo
        }
        outro => panic!("esperada recusa local, veio {outro:?}"),
    }
}

fn desconhecido(r: Result<impl std::fmt::Debug, ErroEnvio>) -> String {
    match r {
        Err(ErroEnvio::ResultadoDesconhecido(m)) => m,
        outro => panic!("esperado resultado desconhecido, veio {outro:?}"),
    }
}

// ---------------------------------------------------------------- ambiente

#[test]
fn ambiente_de_futuros_da_configuracao() {
    let cfg = ConfigBinance::default();
    let demo = ClienteFuturos::para_ambiente(&cfg, Ambiente::Demo).unwrap();
    assert_eq!(demo.base(), "https://demo-fapi.binance.com");
    assert_eq!(demo.ambiente(), Ambiente::Demo);
    let prod = ClienteFuturos::para_ambiente(&cfg, Ambiente::Producao).unwrap();
    assert_eq!(prod.base(), "https://fapi.binance.com");
    assert_eq!(prod.ambiente(), Ambiente::Producao);
    assert_eq!(prod.recv_window_ms(), 5000);
    let cfg = ConfigBinance {
        recv_window_ms: 60_000,
        ..ConfigBinance::default()
    };
    let demo = ClienteFuturos::para_ambiente(&cfg, Ambiente::Demo).unwrap();
    assert_eq!(demo.recv_window_ms(), 60_000);
}

/// Quatro servidores locais (spot e futuros, demo e produção): conta para onde o cliente de
/// futuros de cada ambiente ligou, como a trava da R7.D5.
fn quem_recebe(ambiente: Ambiente) -> [usize; 4] {
    let rt = runtime();
    let servidores: Vec<MockServer> = (0..4).map(|_| rt.block_on(MockServer::start())).collect();
    for s in &servidores {
        rt.block_on(
            Mock::given(path("/fapi/v1/time"))
                .respond_with(ok(json!({ "serverTime": T0 })))
                .mount(s),
        );
        rt.block_on(
            Mock::given(path("/fapi/v2/balance"))
                .respond_with(ok(json!([])))
                .mount(s),
        );
        rt.block_on(
            Mock::given(path("/fapi/v1/premiumIndex"))
                .respond_with(ok(marcacao("50000")))
                .mount(s),
        );
    }
    let cfg = ConfigBinance {
        rest_demo: servidores[0].uri(),
        rest_producao: servidores[1].uri(),
        rest_futuros_demo: servidores[2].uri(),
        rest_futuros_producao: servidores[3].uri(),
        recv_window_ms: 5000,
    };
    let cli = ClienteFuturos::para_ambiente(&cfg, ambiente)
        .unwrap()
        .com_credenciais(credenciais(), CONTA);
    assert_eq!(cli.saldos().unwrap(), vec![]);
    assert_eq!(cli.preco_marcacao(&btc()).unwrap(), d("50000"));
    let n = |s: &MockServer| rt.block_on(s.received_requests()).unwrap().len();
    [
        n(&servidores[0]),
        n(&servidores[1]),
        n(&servidores[2]),
        n(&servidores[3]),
    ]
}

#[test]
fn demo_de_futuros_fala_so_com_a_demo_de_futuros() {
    let [spot_demo, spot_prod, fut_demo, fut_prod] = quem_recebe(Ambiente::Demo);
    assert_eq!(fut_demo, 3, "relógio, saldo e marcação");
    assert_eq!((spot_demo, spot_prod, fut_prod), (0, 0, 0));
}

#[test]
fn producao_de_futuros_fala_so_com_a_producao_de_futuros() {
    let [spot_demo, spot_prod, fut_demo, fut_prod] = quem_recebe(Ambiente::Producao);
    assert_eq!(fut_prod, 3);
    assert_eq!((spot_demo, spot_prod, fut_demo), (0, 0, 0));
}

// ---------------------------------------------------------------- criação

#[test]
fn ordem_a_mercado_vai_com_result_e_os_fills_vem_do_user_trades_da_ordem() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/fapi/v1/order",
        ok(ordem("e-fut-1", "MARKET", "FILLED", "0.010", "0.010")),
    );
    c.responder(
        "GET",
        "/fapi/v1/userTrades",
        ok(json!([
            negocio(8, 4242, "0.004", "50010", "0"),
            negocio(7, 4242, "0.006", "50000", "-1.5"),
        ])),
    );
    let r = c.cliente().criar_ordem(&pedido()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Preenchida);
    assert_eq!(r.ordem.mercado, Mercado::Futuros);
    assert_eq!(r.ordem.id_externo, "4242");
    let ids: Vec<&str> = r.fills.iter().map(|f| f.id_negocio.as_str()).collect();
    assert_eq!(ids, ["7", "8"], "em ordem de id");
    let f = &r.fills[0];
    assert_eq!(f.venue, VENUE_FUTUROS);
    assert_eq!(f.mercado, Mercado::Futuros);
    assert_eq!((f.ambiente, f.conta.as_str()), (Ambiente::Demo, CONTA));
    assert_eq!(f.client_order_id, cid());
    assert_eq!(
        (f.qtd, f.preco, f.pnl_realizado),
        (d("0.006"), d("50000"), d("-1.5"))
    );
    assert_eq!((f.comissao, f.ativo_comissao.as_str()), (d("0.2"), "USDT"));
    assert_eq!(f.lado, LadoOrdem::Compra);

    let q = c.unico("POST", "/fapi/v1/order");
    assert_eq!(q["symbol"], "BTCUSDT");
    assert_eq!(q["side"], "BUY");
    assert_eq!(q["type"], "MARKET");
    assert_eq!(q["quantity"], "0.01");
    assert_eq!(q["newClientOrderId"], "e-fut-1");
    assert_eq!(q["newOrderRespType"], "RESULT");
    for ausente in [
        "reduceOnly",
        "positionSide",
        "closePosition",
        "stopPrice",
        "workingType",
    ] {
        assert!(!q.contains_key(ausente), "{ausente} em {q:?}");
    }
    assert!(q.contains_key("signature") && q.contains_key("timestamp"));
    let p = &c.pedidos_em("/fapi/v1/order")[0];
    assert_eq!(p.headers.get("X-MBX-APIKEY").unwrap(), CHAVE);
    let t = c.unico("GET", "/fapi/v1/userTrades");
    assert_eq!(
        (t["symbol"].as_str(), t["orderId"].as_str()),
        ("BTCUSDT", "4242")
    );
    // O nocional (0,01 × 50000 = 500) foi conferido pela marcação.
    assert_eq!(c.pedidos_em("/fapi/v1/premiumIndex").len(), 1);
}

#[test]
fn ordem_a_mercado_ainda_aberta_volta_sem_fills_e_sem_ler_negocios() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/fapi/v1/order",
        ok(ordem("e-fut-1", "MARKET", "NEW", "0.010", "0")),
    );
    let r = c.cliente().criar_ordem(&pedido()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Aberta);
    assert!(r.fills.is_empty());
    assert!(c.pedidos_em("/fapi/v1/userTrades").is_empty());
}

#[test]
fn stop_vai_reduce_only_pela_marcacao() {
    let c = Cenario::novo();
    c.responder("POST", "/fapi/v1/order", ok(stop_aberto()));
    let r = c.cliente().criar_ordem(&pedido_stop()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Aberta);
    assert_eq!(
        r.ordem.tipo,
        TipoOrdem::StopMercado {
            disparo: d("48500")
        }
    );
    assert!(r.fills.is_empty());
    let q = c.unico("POST", "/fapi/v1/order");
    assert_eq!(q["type"], "STOP_MARKET");
    assert_eq!(q["side"], "SELL");
    assert_eq!(q["stopPrice"], "48500");
    assert_eq!(q["workingType"], "MARK_PRICE");
    assert_eq!(q["reduceOnly"], "true");
    assert_eq!(q["newClientOrderId"], "s-fut-1");
    assert!(!q.contains_key("positionSide") && !q.contains_key("closePosition"));
    // Ordem que só reduz não passa pelo mínimo nocional: a marcação nem é lida.
    assert!(c.pedidos_em("/fapi/v1/premiumIndex").is_empty());
}

#[test]
fn ordem_a_mercado_reduce_only_vai_com_reduce_only_e_sem_conferir_nocional() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/fapi/v1/order",
        ok(com(
            ordem("e-fut-1", "MARKET", "NEW", "0.001", "0"),
            json!({ "side": "SELL", "reduceOnly": true }),
        )),
    );
    let p = PedidoOrdem {
        lado: LadoOrdem::Venda,
        qtd: d("0.001"),
        reduzir_apenas: true,
        ..pedido()
    };
    // 0,001 × 50000 = 50, abaixo do mínimo de 100: vai mesmo assim, porque só reduz.
    c.cliente().criar_ordem(&p).unwrap();
    assert_eq!(c.unico("POST", "/fapi/v1/order")["reduceOnly"], "true");
    assert!(c.pedidos_em("/fapi/v1/premiumIndex").is_empty());
}

#[test]
fn pedido_que_nao_passa_nao_sai_da_maquina() {
    let c = Cenario::novo();
    let cli = c.cliente();
    let casos: Vec<(PedidoOrdem, &str)> = vec![
        (
            PedidoOrdem {
                mercado: Mercado::Spot,
                ..pedido()
            },
            "spot",
        ),
        (
            PedidoOrdem {
                qtd: Decimal::ZERO,
                ..pedido()
            },
            "maior que zero",
        ),
        (
            PedidoOrdem {
                reduzir_apenas: false,
                ..pedido_stop()
            },
            "reduceOnly",
        ),
        (
            PedidoOrdem {
                tipo: TipoOrdem::StopMercado {
                    disparo: Decimal::ZERO,
                },
                ..pedido_stop()
            },
            "disparo do stop",
        ),
        (
            PedidoOrdem {
                tipo: TipoOrdem::StopMercado {
                    disparo: d("48500.05"),
                },
                ..pedido_stop()
            },
            "fora do passo",
        ),
        (
            PedidoOrdem {
                tipo: TipoOrdem::StopMercado { disparo: d("500") },
                ..pedido_stop()
            },
            "abaixo do mínimo",
        ),
        (
            PedidoOrdem {
                tipo: TipoOrdem::StopMercado {
                    disparo: d("5000000"),
                },
                ..pedido_stop()
            },
            "acima do máximo",
        ),
        (
            PedidoOrdem {
                qtd: d("0.0105"),
                ..pedido()
            },
            "passo",
        ),
        (
            PedidoOrdem {
                qtd: d("121"),
                ..pedido()
            },
            "máxim",
        ),
        // 0,001 × 50000 = 50 < 100.
        (
            PedidoOrdem {
                qtd: d("0.001"),
                ..pedido()
            },
            "abaixo do mínimo 100",
        ),
    ];
    for (p, trecho) in casos {
        let m = nao_enviada(cli.criar_ordem(&p));
        assert!(
            m.to_lowercase().contains(&trecho.to_lowercase()),
            "{trecho}: {m}"
        );
    }
    assert!(c.pedidos_em("/fapi/v1/order").is_empty());

    // Sem credenciais, nada sai da máquina, nem a leitura das regras.
    let c = Cenario::novo();
    let m = nao_enviada(c.sem_credenciais().criar_ordem(&pedido()));
    assert!(m.contains("sem credenciais"), "{m}");
    assert!(c.pedidos().is_empty(), "{:?}", c.pedidos());
}

#[test]
fn sem_minimo_nocional_a_marcacao_nao_e_lida() {
    let mut k = contrato();
    k["filters"]
        .as_array_mut()
        .unwrap()
        .retain(|f| f["filterType"] != "MIN_NOTIONAL");
    let c = Cenario::com_contrato(k);
    c.responder(
        "POST",
        "/fapi/v1/order",
        ok(ordem("e-fut-1", "MARKET", "NEW", "0.001", "0")),
    );
    let p = PedidoOrdem {
        qtd: d("0.001"),
        ..pedido()
    };
    c.cliente().criar_ordem(&p).unwrap();
    assert!(c.pedidos_em("/fapi/v1/premiumIndex").is_empty());
}

#[test]
fn contrato_que_nao_serve_bloqueia_a_ordem() {
    let casos = [
        (json!({ "status": "SETTLING" }), "SETTLING"),
        (json!({ "contractType": "CURRENT_QUARTER" }), "perpétuo"),
        (json!({ "marginAsset": "BNB" }), "margem em BNB"),
        (json!({ "orderTypes": ["LIMIT", "MARKET"] }), "STOP_MARKET"),
        (json!({ "orderTypes": ["STOP_MARKET"] }), "ordem MARKET"),
    ];
    for (campos, trecho) in casos {
        let c = Cenario::com_contrato(com(contrato(), campos));
        let m = nao_enviada(c.cliente().criar_ordem(&pedido()));
        assert!(m.contains(trecho), "{trecho}: {m}");
        assert!(c.pedidos_em("/fapi/v1/order").is_empty());
    }
}

#[test]
fn filtro_desconhecido_bloqueia_e_os_conhecidos_viram_regras() {
    let c = Cenario::novo();
    let r = c.cliente().regras_simbolo(&btc()).unwrap();
    assert_eq!(
        (r.qtd_minima, r.qtd_maxima, r.passo_qtd),
        (d("0.001"), d("120"), d("0.001")),
        "LOT_SIZE ∩ MARKET_LOT_SIZE"
    );
    assert_eq!((r.passo_preco, r.nocional_minimo), (d("0.10"), d("100")));

    let mut k = contrato();
    k["filters"]
        .as_array_mut()
        .unwrap()
        .push(json!({ "filterType": "POSITION_RISK_CONTROL" }));
    let c = Cenario::com_contrato(k);
    let m = nao_enviada(c.cliente().criar_ordem(&pedido()));
    assert!(m.contains("POSITION_RISK_CONTROL"), "{m}");
}

#[test]
fn contrato_fora_da_resposta_e_simbolo_desconhecido() {
    let c = Cenario::novo();
    let eth = Simbolo::novo("ETH", "USDT").unwrap();
    assert_eq!(
        c.cliente().regras_simbolo(&eth),
        Err(ErroConsulta::SimboloDesconhecido(eth))
    );
    // O nome bate, mas a base não: resposta inválida.
    let c = Cenario::com_contrato(com(contrato(), json!({ "baseAsset": "XBT" })));
    assert!(matches!(
        c.cliente().regras_simbolo(&btc()),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("XBT")
    ));
}

#[test]
fn exchange_info_vale_quinze_minutos() {
    let c = Cenario::novo();
    let cli = c.cliente();
    cli.regras_simbolo(&btc()).unwrap();
    c.agora.fetch_add(14 * 60_000, Ordering::SeqCst);
    cli.regras_simbolo(&btc()).unwrap();
    assert_eq!(c.pedidos_em("/fapi/v1/exchangeInfo").len(), 1);
    c.agora.fetch_add(60_000, Ordering::SeqCst);
    cli.regras_simbolo(&btc()).unwrap();
    assert_eq!(c.pedidos_em("/fapi/v1/exchangeInfo").len(), 2);
    // Relógio que volta não usa o cache.
    c.agora.fetch_add(-60_000, Ordering::SeqCst);
    cli.regras_simbolo(&btc()).unwrap();
    assert_eq!(c.pedidos_em("/fapi/v1/exchangeInfo").len(), 3);
}

#[test]
fn resposta_aceita_que_nao_confere_e_resultado_desconhecido() {
    let casos: Vec<(PedidoOrdem, Value, &str)> = vec![
        (
            pedido_stop(),
            com(stop_aberto(), json!({ "workingType": "CONTRACT_PRICE" })),
            "MARK_PRICE",
        ),
        (
            pedido_stop(),
            com(stop_aberto(), json!({ "reduceOnly": false })),
            "reduceOnly",
        ),
        (
            pedido_stop(),
            com(stop_aberto(), json!({ "stopPrice": "48000" })),
            "48000",
        ),
        (
            pedido(),
            com(
                ordem("e-fut-1", "MARKET", "NEW", "0.010", "0"),
                json!({ "positionSide": "LONG" }),
            ),
            "positionSide",
        ),
        (
            pedido(),
            com(
                ordem("e-fut-1", "MARKET", "NEW", "0.010", "0"),
                json!({ "closePosition": true }),
            ),
            "closePosition",
        ),
        (
            pedido(),
            ordem("outro-1", "MARKET", "NEW", "0.010", "0"),
            "clientOrderId",
        ),
        (
            pedido(),
            ordem("e-fut-1", "MARKET", "NEW", "0.020", "0"),
            "0.020",
        ),
        (
            pedido(),
            ordem("e-fut-1", "LIMIT", "NEW", "0.010", "0"),
            "LIMIT",
        ),
        (
            pedido(),
            com(
                ordem("e-fut-1", "MARKET", "NEW", "0.010", "0"),
                json!({ "origType": "TAKE_PROFIT_MARKET" }),
            ),
            "TAKE_PROFIT_MARKET",
        ),
        (
            pedido_stop(),
            com(stop_aberto(), json!({ "stopPrice": "0" })),
            "stopPrice zero",
        ),
        (
            pedido(),
            ordem("e-fut-1", "MARKET", "PARTIALLY_FILLED", "0.010", "0.011"),
            "executedQty",
        ),
        (
            pedido(),
            com(
                ordem("e-fut-1", "MARKET", "NEW", "0.010", "0"),
                json!({ "orderId": -1 }),
            ),
            "orderId",
        ),
        (
            pedido(),
            com(
                ordem("e-fut-1", "MARKET", "NEW", "0.010", "0"),
                json!({ "side": "SELL" }),
            ),
            "Venda",
        ),
    ];
    for (p, resposta, trecho) in casos {
        let c = Cenario::novo();
        c.responder("POST", "/fapi/v1/order", ok(resposta));
        let m = desconhecido(c.cliente().criar_ordem(&p));
        assert!(m.contains(trecho), "{trecho}: {m}");
        assert_eq!(c.pedidos_em("/fapi/v1/order").len(), 1, "sem reenvio");
    }
}

#[test]
fn fills_que_nao_somam_ou_nao_sao_lidos_deixam_o_resultado_desconhecido() {
    let casos = [
        (
            ok(json!([negocio(7, 4242, "0.006", "50000", "0")])),
            "somam",
        ),
        (
            ok(json!([
                negocio(7, 4242, "0.006", "50000", "0"),
                negocio(8, 4243, "0.004", "50000", "0"),
            ])),
            "ordem 4243",
        ),
        (erro(500, -1000, "erro"), "não lidos"),
        (
            ok(json!([
                negocio(7, 4242, "0.006", "50000", "0"),
                com(
                    negocio(8, 4242, "0.004", "50000", "0"),
                    json!({ "side": "SELL" }),
                ),
            ])),
            "lado oposto",
        ),
        (
            ok(json!([
                negocio(7, 4242, "0.005", "50000", "0"),
                negocio(7, 4242, "0.005", "50000", "0"),
            ])),
            "repetido",
        ),
    ];
    for (resposta, trecho) in casos {
        let c = Cenario::novo();
        c.responder(
            "POST",
            "/fapi/v1/order",
            ok(ordem("e-fut-1", "MARKET", "FILLED", "0.010", "0.010")),
        );
        c.responder("GET", "/fapi/v1/userTrades", resposta);
        let m = desconhecido(c.cliente().criar_ordem(&pedido()));
        assert!(m.contains(trecho), "{trecho}: {m}");
        assert_eq!(c.pedidos_em("/fapi/v1/order").len(), 1, "sem reenvio");
    }
}

#[test]
fn erros_do_envio() {
    type Esperado = fn(&ErroEnvio) -> bool;
    let casos: Vec<(ResponseTemplate, Esperado)> = vec![
        (erro(400, -2019, "Margin is insufficient."), |e| {
            matches!(e, ErroEnvio::Rejeitada { codigo: -2019, .. })
        }),
        (erro(503, -1008, "Server is currently overloaded"), |e| {
            matches!(e, ErroEnvio::ResultadoDesconhecido(_))
        }),
        (erro(400, -1008, "Server is currently overloaded"), |e| {
            matches!(e, ErroEnvio::ResultadoDesconhecido(_))
        }),
        (erro(400, -1007, "Timeout"), |e| {
            matches!(e, ErroEnvio::ResultadoDesconhecido(_))
        }),
        (ResponseTemplate::new(502), |e| {
            matches!(e, ErroEnvio::ResultadoDesconhecido(_))
        }),
        (
            ResponseTemplate::new(429).insert_header("Retry-After", "7"),
            |e| matches!(e, ErroEnvio::LimiteTaxa { tentar_apos } if tentar_apos.as_secs() == 7),
        ),
    ];
    for (resposta, esperado) in casos {
        let c = Cenario::novo();
        c.responder("POST", "/fapi/v1/order", resposta);
        let e = c.cliente().criar_ordem(&pedido()).unwrap_err();
        assert!(esperado(&e), "{e:?}");
        assert_eq!(c.pedidos_em("/fapi/v1/order").len(), 1, "sem reenvio");
    }
}

// ---------------------------------------------------------------- consulta e cancelamento

#[test]
fn consulta_por_client_id_e_ordem_inexistente() {
    let c = Cenario::novo();
    c.responder("GET", "/fapi/v1/order", ok(stop_aberto()));
    let o = c
        .cliente()
        .consultar_ordem_por_client_id(&btc(), &cid_stop())
        .unwrap()
        .unwrap();
    assert_eq!(o.estado, EstadoRemoto::Aberta);
    let q = c.unico("GET", "/fapi/v1/order");
    assert_eq!(q["origClientOrderId"], "s-fut-1");

    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/order",
        erro(400, -2013, "Order does not exist."),
    );
    assert_eq!(
        c.cliente().consultar_ordem_por_client_id(&btc(), &cid()),
        Ok(None)
    );

    let c = Cenario::novo();
    c.responder("GET", "/fapi/v1/order", ResponseTemplate::new(500));
    assert!(matches!(
        c.cliente().consultar_ordem_por_client_id(&btc(), &cid()),
        Err(ErroConsulta::Indisponivel(_))
    ));
}

#[test]
fn stop_disparado_continua_stop() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/order",
        ok(com(
            stop_aberto(),
            json!({ "type": "MARKET", "status": "FILLED", "executedQty": "0.010" }),
        )),
    );
    let o = c
        .cliente()
        .consultar_ordem_por_client_id(&btc(), &cid_stop())
        .unwrap()
        .unwrap();
    assert_eq!(o.estado, EstadoRemoto::Preenchida);
    assert_eq!(
        o.tipo,
        TipoOrdem::StopMercado {
            disparo: d("48500")
        }
    );
}

#[test]
fn cancelamento_e_so_pelo_id_do_robo() {
    let c = Cenario::novo();
    c.responder(
        "DELETE",
        "/fapi/v1/order",
        ok(com(stop_aberto(), json!({ "status": "CANCELED" }))),
    );
    let r = c.cliente().cancelar_ordem(&btc(), &cid_stop()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Cancelada);
    let q = c.unico("DELETE", "/fapi/v1/order");
    assert_eq!(q["origClientOrderId"], "s-fut-1");
    assert!(!q.contains_key("orderId"));
    let outros: Vec<String> = c
        .pedidos()
        .iter()
        .filter(|p| p.method.as_str() == "DELETE" && p.url.path() != "/fapi/v1/order")
        .map(|p| p.url.path().to_owned())
        .collect();
    assert!(outros.is_empty(), "{outros:?}");
}

#[test]
fn cancelamento_recusado_ou_inconsistente() {
    let c = Cenario::novo();
    c.responder(
        "DELETE",
        "/fapi/v1/order",
        erro(400, -2011, "Unknown order sent."),
    );
    assert!(matches!(
        c.cliente().cancelar_ordem(&btc(), &cid_stop()),
        Err(ErroEnvio::Rejeitada { codigo: -2011, .. })
    ));

    let c = Cenario::novo();
    c.responder(
        "DELETE",
        "/fapi/v1/order",
        ok(com(
            stop_aberto(),
            json!({ "clientOrderId": "manual-1", "status": "CANCELED" }),
        )),
    );
    let m = desconhecido(c.cliente().cancelar_ordem(&btc(), &cid_stop()));
    assert!(m.contains("clientOrderId"), "{m}");
    assert_eq!(c.pedidos_em("/fapi/v1/order").len(), 1, "sem reenvio");

    let c = Cenario::novo();
    c.responder(
        "DELETE",
        "/fapi/v1/order",
        erro(400, -1008, "Server is currently overloaded"),
    );
    desconhecido(c.cliente().cancelar_ordem(&btc(), &cid_stop()));
    assert_eq!(c.pedidos_em("/fapi/v1/order").len(), 1, "sem reenvio");
}

#[test]
fn ordens_abertas_com_ordem_manual() {
    let manual = com(
        ordem("web_manual", "LIMIT", "NEW", "0.020", "0"),
        json!({ "orderId": 99, "price": "40000" }),
    );
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/openOrders",
        ok(json!([stop_aberto(), manual])),
    );
    let cli = c.cliente();
    let todas = cli.ordens_abertas_da_conta(&btc()).unwrap();
    assert_eq!(todas.len(), 2);
    assert_eq!(
        (todas[1].tipo.as_str(), todas[1].preco),
        ("LIMIT", Some(d("40000")))
    );
    assert_eq!(
        (todas[0].tipo.as_str(), todas[0].preco),
        ("STOP_MARKET", None)
    );
    // A lista do robô não esconde a manual: vira erro, como no spot.
    assert!(matches!(
        cli.ordens_abertas(&btc()),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("LIMIT")
    ));

    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/openOrders",
        ok(json!([com(stop_aberto(), json!({ "status": "FILLED" }))])),
    );
    assert!(matches!(
        c.cliente().ordens_abertas(&btc()),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("Preenchida")
    ));

    let c = Cenario::novo();
    c.responder("GET", "/fapi/v1/openOrders", ok(json!([stop_aberto()])));
    let o = c.cliente().ordens_abertas(&btc()).unwrap();
    assert_eq!(o[0].client_order_id, cid_stop());
    assert_eq!(c.unico("GET", "/fapi/v1/openOrders")["symbol"], "BTCUSDT");
}

// ---------------------------------------------------------------- negócios

#[test]
fn negocios_depois_do_cursor_com_pnl_e_client_id_da_ordem() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/userTrades",
        ok(json!([
            negocio(12, 4242, "0.004", "50000", "3.25"),
            negocio(10, 4242, "0.006", "50000", "0"),
            negocio(11, 4242, "0.001", "50000", "-0.5"),
        ])),
    );
    c.responder(
        "GET",
        "/fapi/v1/order",
        ok(ordem("e-fut-1", "MARKET", "FILLED", "0.011", "0.011")),
    );
    let f = c
        .cliente()
        .negocios(&btc(), &Cursor::AposNegocio("10".to_owned()))
        .unwrap();
    let lidos: Vec<(&str, Decimal)> = f
        .iter()
        .map(|f| (f.id_negocio.as_str(), f.pnl_realizado))
        .collect();
    assert_eq!(lidos, [("11", d("-0.5")), ("12", d("3.25"))]);
    assert!(
        f.iter()
            .all(|f| f.client_order_id == cid() && f.venue == VENUE_FUTUROS)
    );
    let q = c.unico("GET", "/fapi/v1/userTrades");
    assert_eq!((q["fromId"].as_str(), q["limit"].as_str()), ("11", "1000"));
    // O clientOrderId veio de uma consulta só (depois, do cache).
    assert_eq!(c.unico("GET", "/fapi/v1/order")["orderId"], "4242");
}

#[test]
fn negocio_de_outro_simbolo_ou_hedge_recusa_a_resposta() {
    for campos in [
        json!({ "symbol": "ETHUSDT" }),
        json!({ "positionSide": "SHORT" }),
        json!({ "qty": "0" }),
        json!({ "commissionAsset": "" }),
    ] {
        let c = Cenario::novo();
        c.responder(
            "GET",
            "/fapi/v1/userTrades",
            ok(json!([com(negocio(1, 4242, "0.01", "50000", "0"), campos)])),
        );
        c.responder(
            "GET",
            "/fapi/v1/order",
            ok(ordem("e-fut-1", "MARKET", "FILLED", "0.01", "0.01")),
        );
        assert!(matches!(
            c.cliente().negocios(&btc(), &Cursor::Inicio),
            Err(ErroConsulta::Indisponivel(_))
        ));
    }
    // A consulta do clientOrderId devolve outra ordem.
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/userTrades",
        ok(json!([negocio(1, 4242, "0.01", "50000", "0")])),
    );
    c.responder(
        "GET",
        "/fapi/v1/order",
        ok(com(
            ordem("e-fut-1", "MARKET", "FILLED", "0.01", "0.01"),
            json!({ "orderId": 999 }),
        )),
    );
    assert!(matches!(
        c.cliente().negocios(&btc(), &Cursor::Inicio),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("999")
    ));
}

// ---------------------------------------------------------------- conta

#[test]
fn carteira_livre_mais_bloqueado_e_o_saldo_da_carteira() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v2/balance",
        ok(json!([
            {"accountAlias": "x", "asset": "USDT", "balance": "1000.5",
             "crossWalletBalance": "1000.5", "crossUnPnl": "12", "availableBalance": "800.5",
             "maxWithdrawAmount": "800.5", "marginAvailable": true, "updateTime": T0},
            {"accountAlias": "x", "asset": "BNB", "balance": "0",
             "crossWalletBalance": "0", "crossUnPnl": "0", "availableBalance": "0",
             "maxWithdrawAmount": "0", "marginAvailable": true, "updateTime": T0},
            {"accountAlias": "x", "asset": "USDC", "balance": "10",
             "crossWalletBalance": "10", "crossUnPnl": "5", "availableBalance": "15",
             "maxWithdrawAmount": "10", "marginAvailable": true, "updateTime": T0},
            {"accountAlias": "x", "asset": "FDUSD", "balance": "10",
             "crossWalletBalance": "10", "crossUnPnl": "-20", "availableBalance": "-10",
             "maxWithdrawAmount": "0", "marginAvailable": true, "updateTime": T0}
        ])),
    );
    let s = c.cliente().saldos().unwrap();
    let lidos: Vec<(&str, Decimal, Decimal)> = s
        .iter()
        .map(|s| (s.ativo.as_str(), s.livre, s.bloqueado))
        .collect();
    assert_eq!(
        lidos,
        [
            ("USDT", d("800.5"), d("200")),
            ("USDC", d("10"), d("0")),
            ("FDUSD", d("0"), d("10")),
        ]
    );
}

#[test]
fn carteira_negativa_e_erro() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v2/balance",
        ok(json!([{"asset": "USDT", "balance": "-1", "availableBalance": "0"}])),
    );
    assert!(matches!(
        c.cliente().saldos(),
        Err(ErroConsulta::Indisponivel(_))
    ));
}

#[test]
fn marcacao_e_ultimo_preco_conferem_o_simbolo() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/ticker/price",
        ok(json!({ "symbol": "BTCUSDT", "price": "50100.5", "time": T0 })),
    );
    let cli = c.cliente();
    assert_eq!(cli.preco_marcacao(&btc()).unwrap(), d("50000"));
    assert_eq!(cli.preco(&btc()).unwrap(), d("50100.5"));
    assert_eq!(c.unico("GET", "/fapi/v1/premiumIndex")["symbol"], "BTCUSDT");

    let c = Cenario::novo();
    c.rt.block_on(c.servidor.reset());
    c.responder(
        "GET",
        "/fapi/v1/premiumIndex",
        ok(com(marcacao("50000"), json!({ "symbol": "ETHUSDT" }))),
    );
    c.responder(
        "GET",
        "/fapi/v1/ticker/price",
        ok(json!({ "symbol": "BTCUSDT", "price": "0" })),
    );
    assert!(matches!(
        c.cliente().preco_marcacao(&btc()),
        Err(ErroConsulta::Indisponivel(_))
    ));
    assert!(matches!(
        c.cliente().preco(&btc()),
        Err(ErroConsulta::Indisponivel(_))
    ));

    let c = Cenario::novo();
    c.rt.block_on(c.servidor.reset());
    c.responder("GET", "/fapi/v1/premiumIndex", ok(marcacao("0")));
    c.responder(
        "GET",
        "/fapi/v1/ticker/price",
        ok(json!({ "symbol": "ETHUSDT", "price": "50100.5" })),
    );
    assert!(matches!(
        c.cliente().preco_marcacao(&btc()),
        Err(ErroConsulta::Indisponivel(_))
    ));
    assert!(matches!(
        c.cliente().preco(&btc()),
        Err(ErroConsulta::Indisponivel(_))
    ));
}

fn linha_posicao(qtd: &str, entrada: &str) -> Value {
    json!({
        "entryPrice": entrada, "breakEvenPrice": "0", "marginType": "isolated",
        "isAutoAddMargin": "false", "isolatedMargin": "0", "leverage": "2",
        "liquidationPrice": "0", "markPrice": "50000", "maxNotionalValue": "1000000",
        "positionAmt": qtd, "notional": "0", "isolatedWallet": "0", "symbol": "BTCUSDT",
        "unRealizedProfit": "0", "positionSide": "BOTH", "updateTime": T0
    })
}

#[test]
fn posicao_com_sinal_e_respostas_que_nao_servem() {
    for (qtd, entrada, esperado) in [
        ("0.010", "49000", (d("0.010"), d("49000"))),
        ("-0.003", "51000.5", (d("-0.003"), d("51000.5"))),
        ("0.000", "0.0", (d("0"), d("0"))),
        // Sem posição, a entrada é zero, venha o que vier.
        ("0.000", "49000", (d("0"), d("0"))),
    ] {
        let c = Cenario::novo();
        c.responder(
            "GET",
            "/fapi/v2/positionRisk",
            ok(json!([linha_posicao(qtd, entrada)])),
        );
        let p = c.cliente().posicao_futuros(&btc()).unwrap();
        assert_eq!((p.qtd, p.entrada), esperado);
        assert_eq!(c.unico("GET", "/fapi/v2/positionRisk")["symbol"], "BTCUSDT");
    }
    for resposta in [
        json!([]),
        json!([linha_posicao("0.01", "49000"), linha_posicao("0", "0")]),
        json!([com(
            linha_posicao("0.01", "49000"),
            json!({ "positionSide": "LONG" })
        )]),
        json!([com(
            linha_posicao("0.01", "49000"),
            json!({ "symbol": "ETHUSDT" })
        )]),
        json!([linha_posicao("0.01", "0")]),
        json!([com(linha_posicao("0", "0"), json!({ "leverage": "0" }))]),
        json!([com(
            linha_posicao("0", "0"),
            json!({ "marginType": "portfolio" })
        )]),
    ] {
        let c = Cenario::novo();
        c.responder("GET", "/fapi/v2/positionRisk", ok(resposta.clone()));
        assert!(
            matches!(
                c.cliente().posicao_futuros(&btc()),
                Err(ErroConsulta::Indisponivel(_))
            ),
            "{resposta}"
        );
    }
}

// ---------------------------------------------------------------- preparação

fn cenario_preparo(margem: &str, alavancagem: &str) -> Cenario {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/positionSide/dual",
        ok(json!({ "dualSidePosition": false })),
    );
    c.responder(
        "POST",
        "/fapi/v1/marginType",
        ok(json!({ "code": 200, "msg": "success" })),
    );
    c.responder(
        "POST",
        "/fapi/v1/leverage",
        ok(json!({ "leverage": 2, "maxNotionalValue": "1000000", "symbol": "BTCUSDT" })),
    );
    c.responder(
        "GET",
        "/fapi/v2/positionRisk",
        ok(json!([com(
            linha_posicao("0", "0"),
            json!({ "marginType": margem, "leverage": alavancagem })
        )])),
    );
    c
}

#[test]
fn preparacao_pede_isolada_e_a_alavancagem_e_devolve_o_que_a_corretora_mostra() {
    let c = cenario_preparo("isolated", "2");
    let p = c.cliente().preparar_futuros(&btc(), 2).unwrap();
    assert_eq!(
        p,
        PreparoFuturos {
            alavancagem: 2,
            margem_isolada: true
        }
    );
    let m = c.unico("POST", "/fapi/v1/marginType");
    assert_eq!(
        (m["symbol"].as_str(), m["marginType"].as_str()),
        ("BTCUSDT", "ISOLATED")
    );
    let l = c.unico("POST", "/fapi/v1/leverage");
    assert_eq!(
        (l["symbol"].as_str(), l["leverage"].as_str()),
        ("BTCUSDT", "2")
    );

    // O que a corretora mostra é o que volta, mesmo diferente do pedido: o motor confere.
    let c = cenario_preparo("cross", "5");
    assert_eq!(
        c.cliente().preparar_futuros(&btc(), 2).unwrap(),
        PreparoFuturos {
            alavancagem: 5,
            margem_isolada: false
        }
    );
}

#[test]
fn preparacao_segue_com_a_recusa_da_binance_e_para_com_falha_de_rede() {
    let c = cenario_preparo("isolated", "2");
    c.responder_se(
        "POST",
        "/fapi/v1/marginType",
        ("symbol", "BTCUSDT"),
        erro(400, -4046, "No need to change margin type."),
    );
    c.responder_se(
        "POST",
        "/fapi/v1/leverage",
        ("symbol", "BTCUSDT"),
        erro(400, -4028, "Leverage 2 is not valid"),
    );
    assert!(
        c.cliente()
            .preparar_futuros(&btc(), 2)
            .unwrap()
            .margem_isolada
    );
    assert_eq!(c.pedidos_em("/fapi/v2/positionRisk").len(), 1);

    let c = cenario_preparo("isolated", "2");
    c.responder_se(
        "POST",
        "/fapi/v1/leverage",
        ("symbol", "BTCUSDT"),
        ResponseTemplate::new(503),
    );
    assert!(matches!(
        c.cliente().preparar_futuros(&btc(), 2),
        Err(ErroConsulta::Indisponivel(_))
    ));
    assert!(c.pedidos_em("/fapi/v2/positionRisk").is_empty());
}

#[test]
fn conta_em_modo_hedge_nao_e_preparada() {
    let c = cenario_preparo("isolated", "2");
    c.responder_se(
        "GET",
        "/fapi/v1/positionSide/dual",
        ("recvWindow", "5000"),
        ok(json!({ "dualSidePosition": true })),
    );
    assert!(matches!(
        c.cliente().preparar_futuros(&btc(), 2),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("hedge")
    ));
    assert!(c.pedidos_em("/fapi/v1/marginType").is_empty());
    assert!(c.pedidos_em("/fapi/v1/leverage").is_empty());
}

// ---------------------------------------------------------------- funding

fn renda(tran: i64, em: i64, valor: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "incomeType": "FUNDING_FEE", "income": valor, "asset": "USDT",
        "info": "", "time": em, "tranId": tran, "tradeId": ""
    })
}

#[test]
fn fundings_com_sinal_em_ordem_e_desde_o_instante() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/fapi/v1/income",
        ok(json!([
            renda(9002, T0 + 28_800_000, "0.12"),
            renda(9001, T0, "-0.25"),
            renda(9000, T0 - 1, "-1"),
        ])),
    );
    let desde = DateTime::from_timestamp_millis(T0).unwrap();
    let f = c.cliente().fundings(&btc(), desde).unwrap();
    let lidos: Vec<(&str, Decimal)> = f.iter().map(|f| (f.id_externo.as_str(), f.valor)).collect();
    assert_eq!(lidos, [("9001", d("-0.25")), ("9002", d("0.12"))]);
    assert!(f.iter().all(|f| f.venue == VENUE_FUTUROS
        && f.ativo == "USDT"
        && f.conta == CONTA
        && f.simbolo == btc()));
    assert_eq!(f[0].em, desde);
    let q = c.unico("GET", "/fapi/v1/income");
    assert_eq!(q["symbol"], "BTCUSDT");
    assert_eq!(q["incomeType"], "FUNDING_FEE");
    assert_eq!(q["startTime"], T0.to_string());
    assert_eq!(q["limit"], "1000");
}

#[test]
fn funding_que_nao_confere_ou_pode_vir_cortado_e_erro() {
    let cheia: Vec<Value> = (0..1000).map(|i| renda(i, T0 + i, "0.01")).collect();
    for resposta in [
        json!([com(renda(1, T0, "0.1"), json!({ "symbol": "ETHUSDT" }))]),
        json!([com(
            renda(1, T0, "0.1"),
            json!({ "incomeType": "COMMISSION" })
        )]),
        json!([com(renda(1, T0, "0.1"), json!({ "asset": "" }))]),
        Value::Array(cheia),
    ] {
        let c = Cenario::novo();
        c.responder("GET", "/fapi/v1/income", ok(resposta));
        let desde = DateTime::from_timestamp_millis(T0).unwrap();
        assert!(matches!(
            c.cliente().fundings(&btc(), desde),
            Err(ErroConsulta::Indisponivel(_))
        ));
    }
}

// ---------------------------------------------------------------- dados públicos

#[test]
fn candles_e_relogio_usam_os_caminhos_de_futuros() {
    let c = Cenario::novo();
    let h = 3_600_000;
    let linha = |abre: i64| {
        json!([
            abre,
            "1",
            "2",
            "0.5",
            "1.5",
            "10",
            abre + h - 1,
            "0",
            1,
            "0",
            "0",
            "0"
        ])
    };
    c.responder(
        "GET",
        "/fapi/v1/klines",
        ok(json!([linha(T0 - 2 * h), linha(T0 - h)])),
    );
    let cli = c.cliente();
    let v = cli
        .candles(&btc(), Timeframe::novo("1h").unwrap(), 2)
        .unwrap();
    assert_eq!(v.len(), 1, "o candle ainda aberto fica de fora");
    assert_eq!(cli.sincronizar_relogio().unwrap(), 2500);
    assert!(
        c.pedidos()
            .iter()
            .all(|p| p.url.path().starts_with("/fapi/")),
        "nenhum caminho do spot"
    );
}

#[test]
fn debug_nao_mostra_a_chave() {
    let c = Cenario::novo();
    let texto = format!("{:?}", c.cliente());
    assert!(
        !texto.contains(CHAVE) && !texto.contains(SEGREDO),
        "{texto}"
    );
    assert!(texto.contains("ClienteFuturos") && texto.contains("Futuros"));
}
