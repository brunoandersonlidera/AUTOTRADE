//! R6.D3: resposta perdida depois do aceite, de ponta a ponta. O emissor e o reconciliador do
//! motor falam com o adaptador Binance de verdade (`autotrade-binance`), que fala com um
//! `wiremock` local; o banco é o SQLite em memória. Nenhum teste chama a Binance.
//!
//! A Binance aceita a ordem e a executa, mas a resposta não chega a tempo (timeout do
//! cliente). Exigido: uma única chamada de criação, intenção em `INCERTA`, e o reconciliador
//! acha a ordem pelo `clientOrderId`, grava os dois negócios **uma vez** e converte a reserva.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use autotrade_armazenamento::{Banco, NovaReserva};
use autotrade_binance::{ClienteBinance, VENUE};
use autotrade_dominio::{
    Ambiente, ClientOrderId, Credenciais, DateTime, Decimal, EstadoOrdem, LadoOrdem, Mercado,
    Simbolo, TipoOrdem, Utc,
};
use autotrade_motor::{
    Decisao, Finalidade, ParametrosReconciliacao, PedidoEmissao, ResultadoEmissao, client_order_id,
    decision_id, emitir, reconciliar,
};
use chrono::TimeZone;
use serde_json::{Value, json};
use tokio::runtime::Runtime;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const CONTA: &str = "principal";

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// 30/12/2026 12:00 UTC + `seg`.
fn t(seg: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 12, 0, 0).unwrap() + chrono::Duration::seconds(seg)
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn decisao() -> Decisao {
    Decisao {
        ambiente: Ambiente::Demo,
        conta: CONTA.into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        candle_em: Utc.with_ymd_and_hms(2026, 12, 30, 11, 0, 0).unwrap(),
        lado: LadoOrdem::Compra,
        finalidade: Finalidade::Entrada,
    }
}

fn pedido() -> PedidoEmissao {
    PedidoEmissao {
        decisao: decisao(),
        tipo: TipoOrdem::Mercado,
        qtd: d("0.001"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        reserva: Some(NovaReserva {
            ativo: "USDT".into(),
            valor: d("100"),
        }),
    }
}

fn cid() -> ClientOrderId {
    client_order_id(&decision_id(&decisao()).unwrap()).unwrap()
}

struct Binance {
    rt: Runtime,
    servidor: MockServer,
}

impl Binance {
    fn nova() -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let servidor = rt.block_on(MockServer::start());
        let b = Binance { rt, servidor };
        b.responder(
            "GET",
            "/api/v3/time",
            json!({"serverTime": t(0).timestamp_millis()}),
        );
        b.responder(
            "GET",
            "/api/v3/exchangeInfo",
            json!({"symbols": [{
                "symbol": "BTCUSDT", "status": "TRADING", "baseAsset": "BTC",
                "quoteAsset": "USDT", "isSpotTradingAllowed": true,
                "orderTypes": ["LIMIT", "MARKET"],
                "filters": [
                    {"filterType": "PRICE_FILTER", "minPrice": "0.01", "maxPrice": "1000000",
                     "tickSize": "0.01"},
                    {"filterType": "LOT_SIZE", "minQty": "0.00001", "maxQty": "9000",
                     "stepSize": "0.00001"}
                ]
            }]}),
        );
        b
    }

    fn montar(&self, m: Mock) {
        self.rt.block_on(m.mount(&self.servidor));
    }

    fn responder(&self, metodo: &str, caminho: &str, corpo: Value) {
        self.montar(
            Mock::given(method(metodo))
                .and(path(caminho))
                .respond_with(ResponseTemplate::new(200).set_body_json(corpo)),
        );
    }

    /// A ordem é aceita e executada; a resposta demora mais que o timeout do cliente.
    fn aceitar_e_perder_a_resposta(&self) {
        let cid = cid();
        self.montar(
            Mock::given(method("POST"))
                .and(path("/api/v3/order"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({
                            "symbol": "BTCUSDT", "orderId": 28, "clientOrderId": cid.como_str(),
                            "transactTime": t(0).timestamp_millis(), "origQty": "0.00100000",
                            "executedQty": "0.00100000", "status": "FILLED", "type": "MARKET",
                            "side": "BUY", "fills": []
                        }))
                        .set_delay(Duration::from_secs(3)),
                ),
        );
    }

    fn ordem_preenchida(&self) {
        self.montar(
            Mock::given(method("GET"))
                .and(path("/api/v3/order"))
                .and(query_param("origClientOrderId", cid().como_str()))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "symbol": "BTCUSDT", "orderId": 28, "orderListId": -1,
                    "clientOrderId": cid().como_str(), "price": "0",
                    "origQty": "0.00100000", "executedQty": "0.00100000",
                    "status": "FILLED", "type": "MARKET", "side": "BUY",
                    "time": t(0).timestamp_millis(), "updateTime": t(0).timestamp_millis()
                }))),
        );
        let negocio = |id: i64, qtd: &str, preco: &str| {
            json!({
                "symbol": "BTCUSDT", "id": id, "orderId": 28, "orderListId": -1,
                "price": preco, "qty": qtd, "quoteQty": "0", "commission": "0.00000050",
                "commissionAsset": "BTC", "time": t(0).timestamp_millis(), "isBuyer": true,
                "isMaker": false, "isBestMatch": true
            })
        };
        self.responder(
            "GET",
            "/api/v3/myTrades",
            json!([
                negocio(701, "0.0006", "90000.00"),
                negocio(702, "0.0004", "90010.00")
            ]),
        );
    }

    fn pedidos(&self, metodo: &str, caminho: &str) -> Vec<Request> {
        self.rt
            .block_on(self.servidor.received_requests())
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.method.as_str() == metodo && r.url.path() == caminho)
            .collect()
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
        ClienteBinance::com_base(self.servidor.uri())
            .unwrap()
            .com_tempo_limite(Duration::from_millis(300))
            .unwrap()
            .com_relogio(|| t(0))
            .com_credenciais(cred, CONTA)
    }
}

#[test]
fn resposta_perdida_apos_aceite_conta_uma_execucao() {
    let b = Binance::nova();
    b.aceitar_e_perder_a_resposta();
    b.ordem_preenchida();
    let cli = b.cliente();
    let mut banco = Banco::em_memoria().unwrap();
    let did = decision_id(&decisao()).unwrap();

    // 1. Envio: sem resposta → INCERTA.
    let r = emitir(&mut banco, &cli, VENUE, &pedido(), t(0)).unwrap();
    assert!(matches!(r, ResultadoEmissao::Incerta { .. }), "{r:?}");
    assert_eq!(
        banco.intencao(&did).unwrap().unwrap().intencao.estado(),
        EstadoOrdem::Incerta
    );
    assert_eq!(b.pedidos("POST", "/api/v3/order").len(), 1);
    let q = b.pedidos("POST", "/api/v3/order")[0]
        .url
        .query()
        .unwrap()
        .to_owned();
    assert!(
        q.contains(&format!("&newClientOrderId={}&", cid().como_str())),
        "{q}"
    );

    // 2. Reconciliação: acha a ordem pelo clientOrderId e grava os dois negócios.
    let p = ParametrosReconciliacao::default();
    let rel = reconciliar(&mut banco, &cli, VENUE, &p, t(60)).unwrap();
    assert_eq!(rel.fills_novos, 2);
    assert_eq!(rel.itens.len(), 1);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Preenchida);
    assert!(
        b.pedidos("GET", "/api/v3/order")[0]
            .url
            .query()
            .unwrap()
            .contains(&format!("origClientOrderId={}", cid().como_str()))
    );

    // 3. Mais ciclos e a mesma decisão de novo: nada muda e nada é reenviado.
    let rel = reconciliar(&mut banco, &cli, VENUE, &p, t(120)).unwrap();
    assert_eq!(rel.fills_novos, 0);
    assert!(rel.itens.is_empty());
    let r = emitir(&mut banco, &cli, VENUE, &pedido(), t(130)).unwrap();
    assert!(
        matches!(
            r,
            ResultadoEmissao::JaExistia {
                estado: EstadoOrdem::Preenchida,
                ..
            }
        ),
        "{r:?}"
    );
    assert_eq!(
        b.pedidos("POST", "/api/v3/order").len(),
        1,
        "uma única criação"
    );

    // 4. Uma execução contabilizada: dois negócios, 0.001 no total, reserva convertida.
    assert_eq!(banco.total_fills().unwrap(), 2);
    let fills = banco
        .fills_da_ordem(VENUE, Ambiente::Demo, CONTA, Mercado::Spot, &cid())
        .unwrap();
    let total: Decimal = fills.iter().map(|f| f.qtd).sum();
    assert_eq!(total, d("0.001"));
    let ids: Vec<&str> = fills.iter().map(|f| f.id_negocio.as_str()).collect();
    assert_eq!(ids, vec!["701", "702"]);
    let reserva = banco.reserva(&did).unwrap().unwrap();
    assert_eq!(reserva.convertido, d("100"));
    assert_eq!(reserva.comprometido(), d("100"));
}

#[test]
fn resposta_perdida_e_ordem_que_nao_aparece_fica_incerta_sem_reenvio() {
    let b = Binance::nova();
    b.aceitar_e_perder_a_resposta();
    b.montar(
        Mock::given(method("GET"))
            .and(path("/api/v3/order"))
            .respond_with(
                ResponseTemplate::new(400)
                    .set_body_json(json!({"code": -2013, "msg": "Order does not exist."})),
            ),
    );
    let cli = b.cliente();
    let mut banco = Banco::em_memoria().unwrap();
    let did = decision_id(&decisao()).unwrap();

    let r = emitir(&mut banco, &cli, VENUE, &pedido(), t(0)).unwrap();
    assert!(matches!(r, ResultadoEmissao::Incerta { .. }), "{r:?}");
    let p = ParametrosReconciliacao::default();
    for (i, seg) in [60, 120].into_iter().enumerate() {
        let rel = reconciliar(&mut banco, &cli, VENUE, &p, t(seg)).unwrap();
        assert_eq!(rel.fills_novos, 0);
        assert_eq!(b.pedidos("GET", "/api/v3/order").len(), i + 1);
    }
    // "Não existe" é inconclusivo: nunca REJEITADA, e o símbolo segue bloqueado.
    let estado = banco.intencao(&did).unwrap().unwrap().intencao.estado();
    assert!(
        matches!(estado, EstadoOrdem::Incerta | EstadoOrdem::EmConciliacao),
        "{estado:?}"
    );
    assert_eq!(b.pedidos("POST", "/api/v3/order").len(), 1, "sem reenvio");
    assert_eq!(banco.total_fills().unwrap(), 0);
}
