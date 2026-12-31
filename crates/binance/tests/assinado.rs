//! R6.D2: pedidos assinados contra um `wiremock` local. Chaves sintéticas; nenhum teste chama a
//! Binance. Os vetores de assinatura foram calculados à parte com o `hmac` da biblioteca padrão
//! do Python (e o primeiro é o caso 2 da RFC 4231).
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use autotrade_binance::{ClienteBinance, ErroBinance, VENUE, assinar};
use autotrade_dominio::config::{ConfigBinance, Timeframe};
use autotrade_dominio::{
    Ambiente, ClientOrderId, Credenciais, DateTime, Decimal, LadoOrdem, Mercado, Segredo, Simbolo,
    TipoOrdem,
};
use autotrade_exchange::{ErroConsulta, ErroEnvio, EstadoRemoto, Exchange, PedidoOrdem};
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CHAVE: &str = "chave-falsa-de-teste";
const SEGREDO: &str = "segredo-falso-de-teste";
const CONTA: &str = "conta-teste";
/// 2027-01-01T00:00:00Z em ms.
const T0: i64 = 1_798_761_600_000;

struct Cenario {
    rt: Runtime,
    servidor: MockServer,
    agora: Arc<AtomicI64>,
}

impl Cenario {
    /// Relógio local em `T0 − 2500 ms`; o servidor responde `T0` em `/api/v3/time`.
    fn novo() -> Self {
        let c = Cenario::sem_tempo();
        c.responder_tempo(T0);
        c
    }

    fn sem_tempo() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let servidor = rt.block_on(MockServer::start());
        let c = Cenario {
            rt,
            servidor,
            agora: Arc::new(AtomicI64::new(T0 - 2500)),
        };
        // Regras do par para o `criar_ordem` da interface (R6.D3): lote de 0.00001, sem
        // filtro nocional a mercado (nenhum `avgPrice`).
        c.responder("GET", "/api/v3/exchangeInfo", ok(info_btc()));
        c
    }

    fn responder_tempo(&self, server_time: i64) {
        self.responder(
            "GET",
            "/api/v3/time",
            ResponseTemplate::new(200).set_body_json(json!({ "serverTime": server_time })),
        );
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
    ClientOrderId::novo("e-abc-1").unwrap()
}

fn pedido() -> PedidoOrdem {
    PedidoOrdem {
        client_order_id: cid(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.00100"),
        reduzir_apenas: false,
    }
}

/// Resposta `FULL` de uma compra a mercado de 0.001 BTC preenchida em dois negócios.
fn full() -> Value {
    json!({
        "symbol": "BTCUSDT",
        "orderId": 28,
        "orderListId": -1,
        "clientOrderId": "e-abc-1",
        "transactTime": T0 + 15,
        "price": "0.00000000",
        "origQty": "0.00100000",
        "executedQty": "0.00100000",
        "origQuoteOrderQty": "0.000000",
        "cummulativeQuoteQty": "90.00500000",
        "status": "FILLED",
        "timeInForce": "GTC",
        "type": "MARKET",
        "side": "BUY",
        "workingTime": T0 + 15,
        "selfTradePreventionMode": "NONE",
        "fills": [
            {"price": "90000.00", "qty": "0.00060000", "commission": "0.00000060",
             "commissionAsset": "BTC", "tradeId": 501},
            {"price": "90012.50", "qty": "0.00040000", "commission": "0.00000040",
             "commissionAsset": "BTC", "tradeId": 502}
        ]
    })
}

fn info_btc() -> Value {
    json!({"symbols": [{
        "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTC", "quoteAsset": "USDT",
        "isSpotTradingAllowed": true, "orderTypes": ["LIMIT", "MARKET"],
        "filters": [
            {"filterType": "PRICE_FILTER", "minPrice": "0.01", "maxPrice": "1000000", "tickSize": "0.01"},
            {"filterType": "LOT_SIZE", "minQty": "0.00001", "maxQty": "9000", "stepSize": "0.00001"},
            {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": false,
             "maxNotional": "9000000", "applyMaxToMarket": false, "avgPriceMins": 5}
        ]
    }]})
}

fn ok(v: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(v)
}

fn erro(status: u16, codigo: i64, msg: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({"code": codigo, "msg": msg}))
}

fn com(mut v: Value, campo: &str, valor: Value) -> Value {
    v[campo] = valor;
    v
}

/// Nada de chave secreta, e a chave da API só no cabeçalho próprio.
fn sem_segredo(r: &Request) {
    let url = r.url.to_string();
    assert!(!url.contains(SEGREDO) && !url.contains(CHAVE), "{url}");
    assert!(!String::from_utf8_lossy(&r.body).contains(SEGREDO));
    for (nome, valor) in &r.headers {
        let v = valor.to_str().unwrap_or_default();
        assert!(!v.contains(SEGREDO), "segredo no cabeçalho {nome}");
        if v.contains(CHAVE) {
            assert_eq!(nome.as_str(), "x-mbx-apikey");
        }
    }
}

// ---------------------------------------------------------------- assinatura

#[test]
fn assinatura_confere_com_vetores_independentes() {
    let s = |t: &str| Segredo::novo(t.to_owned()).unwrap();
    // RFC 4231, caso 2.
    assert_eq!(
        assinar(&s("Jefe"), "what do ya want for nothing?").unwrap(),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
    // Calculado com hmac/hashlib do Python.
    assert_eq!(
        assinar(
            &s(SEGREDO),
            "symbol=BTCUSDT&side=BUY&type=MARKET&quantity=0.001&newClientOrderId=e-abc-1\
             &newOrderRespType=FULL&recvWindow=5000&timestamp=1798761600000"
        )
        .unwrap(),
        "c5db025a675b93259213f37346585779da757af5af72f05f1c07a9936605e1ac"
    );
}

#[test]
fn criar_ordem_assina_com_o_relogio_do_servidor() {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", ok(full()));
    let cli = c.cliente();
    cli.criar_ordem(&pedido()).unwrap();

    let ordens = c.pedidos_em("/api/v3/order");
    assert_eq!(ordens.len(), 1);
    let r = &ordens[0];
    assert_eq!(r.method.as_str(), "POST");
    // Relógio local T0 − 2,5 s, servidor T0: o timestamp vai em T0, e a query inteira é a
    // do vetor do Python, com a assinatura por último.
    assert_eq!(
        r.url.query().unwrap(),
        "symbol=BTCUSDT&side=BUY&type=MARKET&quantity=0.001&newClientOrderId=e-abc-1\
         &newOrderRespType=FULL&recvWindow=5000&timestamp=1798761600000\
         &signature=c5db025a675b93259213f37346585779da757af5af72f05f1c07a9936605e1ac"
    );
    assert_eq!(
        r.headers.get("X-MBX-APIKEY").unwrap().to_str().unwrap(),
        CHAVE
    );
    assert!(r.body.is_empty(), "tudo na query string");
    sem_segredo(r);
    assert_eq!(cli.deslocamento_relogio_ms(), Some(2500));
}

#[test]
fn relogio_e_medido_uma_vez_e_refeito_depois_de_1021() {
    let c = Cenario::novo();
    c.rt.block_on(
        Mock::given(method("POST"))
            .and(path("/api/v3/order"))
            .respond_with(erro(
                400,
                -1021,
                "Timestamp for this request is outside of the recvWindow.",
            ))
            .up_to_n_times(1)
            .mount(&c.servidor),
    );
    c.responder("POST", "/api/v3/order", ok(full()));
    let cli = c.cliente();

    let e = cli.criar_ordem(&pedido()).unwrap_err();
    assert_eq!(
        e,
        ErroEnvio::Rejeitada {
            codigo: -1021,
            motivo: "Timestamp for this request is outside of the recvWindow.".to_owned()
        }
    );
    assert_eq!(
        cli.deslocamento_relogio_ms(),
        None,
        "-1021 descarta a medida"
    );
    assert_eq!(
        c.pedidos_em("/api/v3/order").len(),
        1,
        "o pedido não é repetido"
    );

    // O próximo pedido (outra chamada do ciclo) mede de novo.
    cli.criar_ordem(&pedido()).unwrap();
    cli.criar_ordem(&pedido()).unwrap();
    assert_eq!(c.pedidos_em("/api/v3/time").len(), 2);
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 3);
}

#[test]
fn deslocamento_usa_o_meio_da_ida_e_volta_e_vale_para_os_clones() {
    let c = Cenario::sem_tempo();
    c.responder_tempo(T0 + 10_000);
    let cli = c.cliente();
    assert_eq!(cli.sincronizar_relogio().unwrap(), 12_500);
    let clone = cli.clone();
    assert_eq!(clone.deslocamento_relogio_ms(), Some(12_500));

    let ruim = Cenario::sem_tempo();
    ruim.responder_tempo(0);
    assert!(matches!(
        ruim.cliente().sincronizar_relogio(),
        Err(ErroBinance::RespostaInvalida(_))
    ));

    // Relógio que anda 2 s a cada leitura: lido antes (t), no envio (t+2 s) e depois (t+4 s).
    // O meio da ida e volta é t+2 s.
    let c = Cenario::sem_tempo();
    c.responder_tempo(T0 + 10_000);
    let t = Arc::new(AtomicI64::new(T0));
    let tique = Arc::clone(&t);
    let cli = ClienteBinance::com_base(c.servidor.uri())
        .unwrap()
        .com_relogio(move || {
            DateTime::from_timestamp_millis(tique.fetch_add(2000, Ordering::SeqCst)).unwrap()
        });
    assert_eq!(cli.sincronizar_relogio().unwrap(), 8_000);
}

#[test]
fn relogio_do_servidor_indisponivel_nao_envia_a_ordem() {
    for (resposta, esperado_limite) in [
        (ResponseTemplate::new(503), false),
        (
            ResponseTemplate::new(429).insert_header("Retry-After", "9"),
            true,
        ),
    ] {
        let c = Cenario::sem_tempo();
        c.responder("GET", "/api/v3/time", resposta);
        let e = c.cliente().criar_ordem(&pedido()).unwrap_err();
        if esperado_limite {
            assert_eq!(
                e,
                ErroEnvio::LimiteTaxa {
                    tentar_apos: Duration::from_secs(9)
                }
            );
        } else {
            assert!(
                matches!(&e, ErroEnvio::Rejeitada { codigo: 0, motivo } if motivo.starts_with("não enviada")),
                "{e:?}"
            );
        }
        assert!(c.pedidos_em("/api/v3/order").is_empty());
    }
}

// ---------------------------------------------------------------- resposta da criação

#[test]
fn resposta_full_vira_ordem_e_fills() {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", ok(full()));
    let r = c.cliente().criar_ordem(&pedido()).unwrap();

    let o = &r.ordem;
    assert_eq!(o.client_order_id, cid());
    assert_eq!(o.id_externo, "28");
    assert_eq!(
        (o.mercado, o.lado, o.tipo),
        (Mercado::Spot, LadoOrdem::Compra, TipoOrdem::Mercado)
    );
    assert_eq!((o.qtd, o.qtd_executada), (d("0.001"), d("0.001")));
    assert_eq!(o.estado, EstadoRemoto::Preenchida);

    assert_eq!(r.fills.len(), 2);
    let f = &r.fills[1];
    assert_eq!(f.venue, VENUE);
    assert_eq!(f.ambiente, Ambiente::Demo);
    assert_eq!(f.conta, CONTA);
    assert_eq!(f.simbolo, btc());
    assert_eq!(f.id_ordem, "28");
    assert_eq!(f.client_order_id, cid());
    assert_eq!(f.id_negocio, "502");
    assert_eq!(f.lado, LadoOrdem::Compra);
    assert_eq!((f.qtd, f.preco), (d("0.0004"), d("90012.5")));
    assert_eq!(
        (f.comissao, f.ativo_comissao.as_str()),
        (d("0.0000004"), "BTC")
    );
    assert_eq!(f.em, DateTime::from_timestamp_millis(T0 + 15).unwrap());
}

#[test]
fn venda_e_expirada_parcial() {
    let c = Cenario::novo();
    let mut v = full();
    v["side"] = json!("SELL");
    v["status"] = json!("EXPIRED");
    v["executedQty"] = json!("0.00060000");
    v["fills"] = json!([v["fills"][0].clone()]);
    c.responder("POST", "/api/v3/order", ok(v));
    let mut p = pedido();
    p.lado = LadoOrdem::Venda;
    let r = c.cliente().criar_ordem(&p).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Expirada);
    assert_eq!(r.ordem.qtd_executada, d("0.0006"));
    assert_eq!(r.fills.len(), 1);
    assert!(
        c.pedidos_em("/api/v3/order")[0]
            .url
            .query()
            .unwrap()
            .contains("side=SELL")
    );
}

#[test]
fn ordem_aberta_sem_fills_e_aceita() {
    let c = Cenario::novo();
    let mut v = full();
    v["status"] = json!("NEW");
    v["executedQty"] = json!("0.00000000");
    v["fills"] = json!([]);
    c.responder("POST", "/api/v3/order", ok(v));
    let r = c.cliente().criar_ordem(&pedido()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Aberta);
    assert!(r.fills.is_empty());
}

// ---------------------------------------------------------------- erros do envio

fn envio_com(r: ResponseTemplate) -> (ErroEnvio, usize) {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", r);
    let e = c.cliente().criar_ordem(&pedido()).unwrap_err();
    (e, c.pedidos_em("/api/v3/order").len())
}

fn desconhecido(e: &ErroEnvio) -> bool {
    matches!(e, ErroEnvio::ResultadoDesconhecido(_))
}

#[test]
fn falha_do_servidor_e_1007_sao_resultado_desconhecido() {
    let casos = [
        ResponseTemplate::new(500),
        ResponseTemplate::new(502).set_body_string("<html>bad gateway</html>"),
        ResponseTemplate::new(503).set_body_json(json!({"code": -1007, "msg": "Timeout"})),
        erro(
            400,
            -1007,
            "Timeout waiting for response from backend server. Send status unknown; execution status unknown.",
        ),
        erro(409, -2022, "conflito"),
        ResponseTemplate::new(403).set_body_string("<html>WAF</html>"),
        ResponseTemplate::new(400).set_body_string(""),
        // 5xx com código da Binance que não é -1007: continua desconhecido.
        erro(
            500,
            -1000,
            "An unknown error occurred while processing the request.",
        ),
    ];
    for r in casos {
        let (e, envios) = envio_com(r);
        assert!(desconhecido(&e), "{e:?}");
        assert_eq!(envios, 1, "nenhuma repetição automática");
    }
}

#[test]
fn recusa_com_codigo_da_binance_e_rejeitada() {
    for (codigo, msg) in [
        (
            -2010,
            "Account has insufficient balance for requested action.",
        ),
        (-1013, "Filter failure: LOT_SIZE"),
        (-1022, "Signature for this request is not valid."),
        (
            -1102,
            "Mandatory parameter 'quantity' was not sent, was empty/null, or malformed.",
        ),
    ] {
        let (e, envios) = envio_com(erro(400, codigo, msg));
        assert_eq!(
            e,
            ErroEnvio::Rejeitada {
                codigo,
                motivo: msg.to_owned()
            }
        );
        assert_eq!(envios, 1);
    }
}

#[test]
fn aceite_com_corpo_ilegivel_ou_inconsistente_e_resultado_desconhecido() {
    let mut casos = vec![
        ResponseTemplate::new(200).set_body_string("{"),
        ResponseTemplate::new(200).set_body_string(""),
        ok(json!({"symbol": "BTCUSDT"})),
    ];
    for v in [
        com(full(), "clientOrderId", json!("outro-id")),
        com(full(), "symbol", json!("ETHUSDT")),
        com(full(), "side", json!("SELL")),
        com(full(), "origQty", json!("0.00200000")),
        com(full(), "executedQty", json!("0.00200000")),
        com(full(), "executedQty", json!("0.00090000")),
        com(full(), "status", json!("STATUS_NOVO")),
        com(full(), "type", json!("LIMIT")),
        com(full(), "fills", json!([])),
        com(full(), "transactTime", Value::Null),
        com(full(), "executedQty", json!("-1")),
        com(full(), "orderId", json!(-5)),
    ] {
        casos.push(ok(v));
    }
    let mut fill_ruim = full();
    fill_ruim["fills"][0]["price"] = json!("0");
    casos.push(ok(fill_ruim));
    let mut sem_ativo = full();
    sem_ativo["fills"][0]["commissionAsset"] = json!("");
    casos.push(ok(sem_ativo));
    let mut comissao_negativa = full();
    comissao_negativa["fills"][0]["commission"] = json!("-0.00000060");
    casos.push(ok(comissao_negativa));

    for r in casos {
        let (e, envios) = envio_com(r);
        assert!(desconhecido(&e), "{e:?}");
        assert_eq!(envios, 1);
    }
}

#[test]
fn timeout_e_queda_da_conexao_sao_resultado_desconhecido() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/api/v3/order",
        ok(full()).set_delay(Duration::from_secs(3)),
    );
    let cli = c
        .cliente()
        .com_tempo_limite(Duration::from_millis(300))
        .unwrap();
    let e = cli.criar_ordem(&pedido()).unwrap_err();
    assert!(desconhecido(&e), "{e:?}");
    let texto = e.to_string();
    for proibido in ["signature", "timestamp=", SEGREDO, CHAVE, "127.0.0.1"] {
        assert!(
            !texto.contains(proibido),
            "mensagem com {proibido}: {texto}"
        );
    }

    // Relógio já medido, servidor some: a conexão é recusada depois do envio começar.
    let c = Cenario::novo();
    let cli = c.cliente();
    cli.sincronizar_relogio().unwrap();
    cli.info_vigente(&btc()).unwrap();
    let Cenario { rt, servidor, .. } = c;
    rt.block_on(async move { drop(servidor) });
    let e = cli.criar_ordem(&pedido()).unwrap_err();
    assert!(desconhecido(&e), "{e:?}");
}

#[test]
fn redirecionamento_nao_e_seguido() {
    let c = Cenario::novo();
    let desvio = format!("{}/desvio", c.servidor.uri());
    for (metodo, caminho) in [("POST", "/api/v3/order"), ("GET", "/api/v3/klines")] {
        c.responder(
            metodo,
            caminho,
            ResponseTemplate::new(302).insert_header("Location", desvio.as_str()),
        );
    }
    c.responder("POST", "/desvio", ok(full()));
    c.responder("GET", "/desvio", ok(json!([])));
    let cli = c.cliente();

    let e = cli.criar_ordem(&pedido()).unwrap_err();
    assert!(desconhecido(&e), "{e:?}");
    let e = cli
        .candles(&btc(), Timeframe::novo("1h").unwrap(), 1)
        .unwrap_err();
    assert!(
        matches!(e, ErroBinance::Recusada { status: 302, .. }),
        "{e:?}"
    );
    assert!(c.pedidos_em("/desvio").is_empty(), "o 302 não foi seguido");
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 1);
}

#[test]
fn pedido_que_o_spot_nao_aceita_nao_sai_da_maquina() {
    let c = Cenario::novo();
    let cli = c.cliente();
    let mut futuros = pedido();
    futuros.mercado = Mercado::Futuros;
    let mut stop = pedido();
    stop.tipo = TipoOrdem::StopMercado {
        disparo: d("80000"),
    };
    let mut reduzir = pedido();
    reduzir.reduzir_apenas = true;
    let mut zero = pedido();
    zero.qtd = Decimal::ZERO;
    for p in [futuros, stop, reduzir, zero] {
        let e = cli.criar_ordem(&p).unwrap_err();
        assert!(
            matches!(&e, ErroEnvio::Rejeitada { codigo: 0, motivo } if motivo.starts_with("não enviada")),
            "{e:?}"
        );
    }
    let e = c.sem_credenciais().criar_ordem(&pedido()).unwrap_err();
    assert_eq!(
        e,
        ErroEnvio::Rejeitada {
            codigo: 0,
            motivo: "não enviada: sem credenciais".to_owned()
        }
    );
    assert!(c.pedidos().is_empty(), "nem o relógio foi consultado");
}

// ---------------------------------------------------------------- 429 e 418

#[test]
fn limite_de_taxa_suspende_todos_os_pedidos_ate_o_retry_after() {
    let c = Cenario::novo();
    c.responder(
        "POST",
        "/api/v3/order",
        erro(429, -1003, "Too many requests").insert_header("Retry-After", "30"),
    );
    c.responder(
        "GET",
        "/api/v3/klines",
        ResponseTemplate::new(200).set_body_json(json!([])),
    );
    let cli = c.cliente();
    let clone = cli.clone();
    let h1 = Timeframe::novo("1h").unwrap();

    assert_eq!(
        cli.criar_ordem(&pedido()).unwrap_err(),
        ErroEnvio::LimiteTaxa {
            tentar_apos: Duration::from_secs(30)
        }
    );
    let antes = c.pedidos().len();

    c.avancar(10_000);
    assert_eq!(
        clone.criar_ordem(&pedido()).unwrap_err(),
        ErroEnvio::LimiteTaxa {
            tentar_apos: Duration::from_secs(20)
        }
    );
    assert_eq!(
        cli.candles(&btc(), h1, 5).unwrap_err(),
        ErroBinance::LimiteTaxa {
            status: 429,
            tentar_apos: Duration::from_secs(20)
        }
    );
    assert!(matches!(
        cli.consultar_ordem_por_client_id(&btc(), &cid()),
        Err(ErroConsulta::LimiteTaxa { .. })
    ));
    assert!(cli.suspenso_ate().is_some());
    assert_eq!(c.pedidos().len(), antes, "suspenso: nada vai à rede");

    c.avancar(20_000);
    assert_eq!(cli.suspenso_ate(), None);
    cli.candles(&btc(), h1, 5).unwrap();
    assert_eq!(c.pedidos().len(), antes + 1);
}

#[test]
fn bloqueio_418_respeita_o_retry_after_e_nao_encurta() {
    let c = Cenario::novo();
    c.rt.block_on(
        Mock::given(method("POST"))
            .and(path("/api/v3/order"))
            .respond_with(
                erro(418, -1003, "Way too much request weight used; IP banned")
                    .insert_header("Retry-After", "120"),
            )
            .up_to_n_times(1)
            .mount(&c.servidor),
    );
    c.responder(
        "GET",
        "/api/v3/order",
        erro(429, -1003, "Too many requests").insert_header("Retry-After", "5"),
    );
    let cli = c.cliente();
    assert_eq!(
        cli.criar_ordem(&pedido()).unwrap_err(),
        ErroEnvio::LimiteTaxa {
            tentar_apos: Duration::from_secs(120)
        }
    );
    c.avancar(119_000);
    assert!(matches!(
        cli.cancelar_ordem(&btc(), &cid()),
        Err(ErroEnvio::LimiteTaxa { tentar_apos }) if tentar_apos == Duration::from_secs(1)
    ));
    c.avancar(1_000);
    // Acabou o bloqueio; um 429 curto depois não estende nem encurta além do que diz.
    assert!(matches!(
        cli.consultar_ordem_por_client_id(&btc(), &cid()),
        Err(ErroConsulta::LimiteTaxa { tentar_apos }) if tentar_apos == Duration::from_secs(5)
    ));
    assert_eq!(c.pedidos_em("/api/v3/order").len(), 2);
}

#[test]
fn um_429_curto_nao_encurta_um_bloqueio_maior() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/klines",
        erro(418, -1003, "IP banned").insert_header("Retry-After", "300"),
    );
    let cli = c.cliente();
    let h1 = Timeframe::novo("1h").unwrap();
    cli.candles(&btc(), h1, 1).unwrap_err();
    let ate = cli.suspenso_ate().unwrap();
    // Um clone sem saber do bloqueio também é barrado.
    assert!(matches!(
        cli.clone().criar_ordem(&pedido()),
        Err(ErroEnvio::LimiteTaxa { .. })
    ));
    assert_eq!(cli.suspenso_ate(), Some(ate));
    assert_eq!(
        ate,
        DateTime::from_timestamp_millis(T0 - 2500 + 300_000).unwrap()
    );
}

#[test]
fn resposta_429_atrasada_nao_encurta_o_bloqueio_de_outro_pedido() {
    // Dois pedidos em voo: o 418 de 300 s chega primeiro; o 429 de 5 s, depois.
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/klines",
        erro(429, -1003, "Too many requests")
            .insert_header("Retry-After", "5")
            .set_delay(Duration::from_millis(800)),
    );
    c.responder(
        "GET",
        "/api/v3/avgPrice",
        erro(418, -1003, "IP banned").insert_header("Retry-After", "300"),
    );
    let cli = c.cliente();
    let lento = cli.clone();
    let fio_lento =
        std::thread::spawn(move || lento.candles(&btc(), Timeframe::novo("1h").unwrap(), 1));
    std::thread::sleep(Duration::from_millis(300));
    let e = cli.preco_medio(&btc()).unwrap_err();
    assert!(
        matches!(e, ErroBinance::LimiteTaxa { status: 418, .. }),
        "{e:?}"
    );
    let e = fio_lento.join().unwrap().unwrap_err();
    assert_eq!(
        e,
        ErroBinance::LimiteTaxa {
            status: 429,
            tentar_apos: Duration::from_secs(5)
        }
    );
    assert_eq!(c.pedidos().len(), 2, "os dois saíram antes do bloqueio");
    let fim = DateTime::from_timestamp_millis(T0 - 2500 + 300_000).unwrap();
    assert_eq!(cli.suspenso_ate(), Some(fim));
}

// ---------------------------------------------------------------- consulta e cancelamento

fn ordem_consultada(status: &str, executada: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "orderId": 28, "orderListId": -1, "clientOrderId": "e-abc-1",
        "price": "0.00000000", "origQty": "0.00100000", "executedQty": executada,
        "origQuoteOrderQty": "0.000000", "cummulativeQuoteQty": "0.00000000",
        "status": status, "timeInForce": "GTC", "type": "MARKET", "side": "BUY",
        "time": T0, "updateTime": T0, "isWorking": true, "workingTime": T0,
        "selfTradePreventionMode": "NONE"
    })
}

#[test]
fn consulta_pelo_client_order_id() {
    let c = Cenario::novo();
    c.responder(
        "GET",
        "/api/v3/order",
        ok(ordem_consultada("PARTIALLY_FILLED", "0.0004")),
    );
    let o = c
        .cliente()
        .consultar_ordem_por_client_id(&btc(), &cid())
        .unwrap()
        .unwrap();
    assert_eq!(o.estado, EstadoRemoto::Parcial);
    assert_eq!(o.qtd_executada, d("0.0004"));
    assert_eq!(o.id_externo, "28");

    let r = &c.pedidos_em("/api/v3/order")[0];
    assert_eq!(r.method.as_str(), "GET");
    let q = r.url.query().unwrap();
    assert!(q.starts_with("symbol=BTCUSDT&origClientOrderId=e-abc-1&recvWindow=5000&timestamp="));
    assert!(q.contains("&signature="));
    sem_segredo(r);
}

#[test]
fn estados_da_binance() {
    for (s, esperado) in [
        ("NEW", EstadoRemoto::Aberta),
        ("PENDING_NEW", EstadoRemoto::Aberta),
        ("PENDING_CANCEL", EstadoRemoto::Aberta),
        ("PARTIALLY_FILLED", EstadoRemoto::Parcial),
        ("FILLED", EstadoRemoto::Preenchida),
        ("CANCELED", EstadoRemoto::Cancelada),
        ("REJECTED", EstadoRemoto::Rejeitada),
        ("EXPIRED", EstadoRemoto::Expirada),
        ("EXPIRED_IN_MATCH", EstadoRemoto::Expirada),
    ] {
        let c = Cenario::novo();
        c.responder("GET", "/api/v3/order", ok(ordem_consultada(s, "0")));
        let o = c
            .cliente()
            .consultar_ordem_por_client_id(&btc(), &cid())
            .unwrap()
            .unwrap();
        assert_eq!(o.estado, esperado, "{s}");
    }
}

#[test]
fn consulta_sem_ordem_ou_com_erro() {
    let consulta = |r: ResponseTemplate| {
        let c = Cenario::novo();
        c.responder("GET", "/api/v3/order", r);
        c.cliente().consultar_ordem_por_client_id(&btc(), &cid())
    };
    assert_eq!(
        consulta(erro(400, -2013, "Order does not exist.")),
        Ok(None)
    );
    assert_eq!(
        consulta(erro(400, -1121, "Invalid symbol.")),
        Err(ErroConsulta::SimboloDesconhecido(btc()))
    );
    for r in [
        ResponseTemplate::new(503),
        erro(400, -1022, "Signature for this request is not valid."),
        ok(com(
            ordem_consultada("NEW", "0"),
            "clientOrderId",
            json!("outro"),
        )),
        ok(ordem_consultada("NOVO", "0")),
        ok(ordem_consultada("NEW", "0.002")),
        ok(ordem_consultada("NEW", "-1")),
        ResponseTemplate::new(200).set_body_string("{"),
    ] {
        assert!(matches!(consulta(r), Err(ErroConsulta::Indisponivel(_))));
    }
    let c = Cenario::novo();
    assert!(matches!(
        c.sem_credenciais().consultar_ordem_por_client_id(&btc(), &cid()),
        Err(ErroConsulta::Indisponivel(m)) if m.contains("sem credenciais")
    ));
}

fn cancelada(orig: &str) -> Value {
    json!({
        "symbol": "BTCUSDT", "origClientOrderId": orig, "orderId": 28, "orderListId": -1,
        "clientOrderId": "cancelamento-gerado", "transactTime": T0 + 99,
        "price": "0.00000000", "origQty": "0.00100000", "executedQty": "0.00040000",
        "origQuoteOrderQty": "0.000000", "cummulativeQuoteQty": "36.00000000",
        "status": "CANCELED", "timeInForce": "GTC", "type": "MARKET", "side": "BUY",
        "selfTradePreventionMode": "NONE"
    })
}

#[test]
fn cancelamento_pelo_client_order_id() {
    let c = Cenario::novo();
    c.responder("DELETE", "/api/v3/order", ok(cancelada("e-abc-1")));
    let r = c.cliente().cancelar_ordem(&btc(), &cid()).unwrap();
    assert_eq!(r.ordem.estado, EstadoRemoto::Cancelada);
    assert_eq!(r.ordem.client_order_id, cid());
    assert_eq!(r.ordem.qtd_executada, d("0.0004"));
    let pedido = &c.pedidos_em("/api/v3/order")[0];
    assert_eq!(pedido.method.as_str(), "DELETE");
    assert!(
        pedido
            .url
            .query()
            .unwrap()
            .starts_with("symbol=BTCUSDT&origClientOrderId=e-abc-1&recvWindow=5000")
    );
    sem_segredo(pedido);
}

#[test]
fn cancelamento_com_erro() {
    let cancelar = |r: ResponseTemplate| {
        let c = Cenario::novo();
        c.responder("DELETE", "/api/v3/order", r);
        let e = c.cliente().cancelar_ordem(&btc(), &cid()).unwrap_err();
        assert_eq!(c.pedidos_em("/api/v3/order").len(), 1);
        e
    };
    assert_eq!(
        cancelar(erro(400, -2011, "Unknown order sent.")),
        ErroEnvio::Rejeitada {
            codigo: -2011,
            motivo: "Unknown order sent.".to_owned()
        }
    );
    for r in [
        ResponseTemplate::new(500),
        erro(
            400,
            -1007,
            "Timeout waiting for response from backend server.",
        ),
        ok(cancelada("outro-id")),
        ok(com(cancelada("e-abc-1"), "origClientOrderId", Value::Null)),
    ] {
        assert!(desconhecido(&cancelar(r)));
    }
}

// ---------------------------------------------------------------- ambiente e segredo

#[test]
fn ambiente_da_configuracao() {
    let cfg = ConfigBinance::default();
    let demo = ClienteBinance::para_ambiente(&cfg, Ambiente::Demo).unwrap();
    assert_eq!(demo.base(), "https://demo-api.binance.com");
    assert_eq!(demo.ambiente(), Ambiente::Demo);
    let prod = ClienteBinance::para_ambiente(&cfg, Ambiente::Producao).unwrap();
    assert_eq!(prod.base(), "https://api.binance.com");
    assert_eq!(prod.ambiente(), Ambiente::Producao);
    assert_eq!(prod.recv_window_ms(), 5000);
}

#[test]
fn recv_window_e_ambiente_da_configuracao_vao_no_pedido_e_nos_fills() {
    let c = Cenario::novo();
    c.responder("POST", "/api/v3/order", ok(full()));
    // A validação da config exige https; aqui a struct é montada direto para apontar ao
    // wiremock.
    let cfg = ConfigBinance {
        rest_producao: c.servidor.uri(),
        rest_demo: "https://demo-api.binance.com".to_owned(),
        recv_window_ms: 60_000,
        ..ConfigBinance::default()
    };
    let agora = Arc::clone(&c.agora);
    let cli = ClienteBinance::para_ambiente(&cfg, Ambiente::Producao)
        .unwrap()
        .com_relogio(move || DateTime::from_timestamp_millis(agora.load(Ordering::SeqCst)).unwrap())
        .com_credenciais(credenciais(), "principal");
    let r = cli.criar_ordem(&pedido()).unwrap();
    assert!(
        r.fills
            .iter()
            .all(|f| f.ambiente == Ambiente::Producao && f.conta == "principal")
    );
    let q = c.pedidos_em("/api/v3/order")[0]
        .url
        .query()
        .unwrap()
        .to_owned();
    assert!(q.contains("&recvWindow=60000&"), "{q}");
}

#[test]
fn debug_e_erros_nao_mostram_a_chave() {
    let c = Cenario::novo();
    let cli = c.cliente();
    let texto = format!("{cli:?}");
    assert!(
        !texto.contains(CHAVE) && !texto.contains(SEGREDO),
        "{texto}"
    );
    assert!(texto.contains("com_credenciais: true"));
}
