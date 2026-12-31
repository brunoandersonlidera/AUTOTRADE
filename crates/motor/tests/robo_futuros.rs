//! Laço do robô em futuros (R8.D3) contra a corretora falsa: nada vai à rede.
#![allow(clippy::unwrap_used)]

use autotrade_armazenamento::{Banco, PosicaoAberta, Protecao};
use autotrade_dominio::config::{ConfigRisco, Timeframe};
use autotrade_dominio::{
    Ambiente, Candle, DateTime, Decimal, DecisionId, EstadoOrdem, Funding, Lado, LadoOrdem,
    Mercado, Simbolo, TipoOrdem, Utc,
};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::{
    Cancelamento, Comportamento, EstadoRemoto, Exchange, ExchangeFalsa, Metodo, OrdemRemota,
    RegrasSimbolo,
};
use autotrade_motor::{
    ConfigRobo, Evento, MotivoSaida, RelatorioCiclo, ResultadoCancelamento, ResultadoEmissao, Robo,
};
use autotrade_risco::{LimitesVenue, PoliticaRisco};
use chrono::{Duration, TimeZone};

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn h1() -> Timeframe {
    Timeframe::novo("1h").unwrap()
}

fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 10, 0, 0).unwrap()
}

/// Instante logo depois do fechamento do candle que abre em `t0 + h` horas.
fn depois(h: i64) -> DateTime<Utc> {
    t0() + Duration::hours(h + 1) + Duration::minutes(1)
}

fn serie(ultimo_em: DateTime<Utc>, fechamentos: &[Decimal]) -> Vec<Candle> {
    let n = fechamentos.len() as i64;
    fechamentos
        .iter()
        .enumerate()
        .map(|(i, &c)| {
            let a = ultimo_em - Duration::hours(n - 1 - i as i64);
            Candle::novo(a, a + Duration::hours(1), c, c, c, c, d("1"), true).unwrap()
        })
        .collect()
}

/// Cruzamento de alta só no último candle.
fn alta(ultimo_em: DateTime<Utc>) -> Vec<Candle> {
    let mut c: Vec<Decimal> = (0..299).map(|i| Decimal::from(400 - i)).collect();
    c.push(d("150"));
    serie(ultimo_em, &c)
}

/// Cruzamento de baixa só no último candle.
fn baixa(ultimo_em: DateTime<Utc>) -> Vec<Candle> {
    let mut c: Vec<Decimal> = (0..299).map(|i| Decimal::from(100 + i)).collect();
    c.push(d("300"));
    serie(ultimo_em, &c)
}

fn plana(ultimo_em: DateTime<Utc>) -> Vec<Candle> {
    serie(ultimo_em, &[d("100"); 300])
}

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

/// Último preço e marcação iguais (`preco`); cruzamento de alta no candle de `t0`.
fn falsa(preco: &str) -> ExchangeFalsa {
    let f = ExchangeFalsa::nova();
    f.definir_conta("binance-futuros", "principal")
        .definir_regras(regras())
        .definir_preco(&btc(), d(preco))
        .definir_saldo("USDT", d("1000"), Decimal::ZERO)
        .definir_candles(&btc(), h1(), alta(t0()))
        .definir_agora(depois(0));
    f.definir_preco_marcacao(&btc(), d(preco));
    f
}

/// Move último preço e marcação juntos; devolve os fills de stops disparados.
fn mover(f: &ExchangeFalsa, preco: &str) -> usize {
    f.definir_preco(&btc(), d(preco));
    f.definir_preco_marcacao(&btc(), d(preco)).len()
}

const VENUE: &str = "binance-futuros";

fn config() -> ConfigRobo {
    let risco = ConfigRisco::default();
    let limites = LimitesVenue::da_config(&risco)
        .unwrap()
        .com_orcamento("USDT", d("1000"))
        .unwrap();
    ConfigRobo {
        venue: VENUE.into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        pares: vec![btc()],
        moeda_cotacao: "USDT".into(),
        timeframe: h1(),
        estrategia: EmaCross::nova(2, 4, None).unwrap(),
        mercado: Mercado::Futuros,
        alavancagem: 2,
        politica: PoliticaRisco::nova(1).com_venue(VENUE, limites),
        risco,
        reconciliacao: Default::default(),
        prazo_preparada: Duration::hours(2),
    }
}

fn ciclo(
    cfg: &ConfigRobo,
    b: &mut Banco,
    ex: &dyn Exchange,
    agora: DateTime<Utc>,
) -> RelatorioCiclo {
    Robo::novo(cfg.clone(), b, ex)
        .unwrap()
        .ciclo(agora)
        .unwrap()
}

fn entrada(r: &RelatorioCiclo) -> (Decimal, Protecao, ResultadoEmissao) {
    r.eventos
        .iter()
        .find_map(|e| match e {
            Evento::Entrada {
                qtd,
                protecao,
                resultado,
                ..
            } => Some((*qtd, *protecao, resultado.clone())),
            _ => None,
        })
        .unwrap_or_else(|| panic!("sem entrada: {:?}", r.eventos))
}

fn tem_entrada(r: &RelatorioCiclo) -> bool {
    r.eventos
        .iter()
        .any(|e| matches!(e, Evento::Entrada { .. }))
}

fn stops(r: &RelatorioCiclo) -> Vec<(Decimal, Decimal, ResultadoEmissao)> {
    r.eventos
        .iter()
        .filter_map(|e| match e {
            Evento::StopCorretora {
                qtd,
                disparo,
                resultado,
                ..
            } => Some((*qtd, *disparo, resultado.clone())),
            _ => None,
        })
        .collect()
}

fn saidas(r: &RelatorioCiclo) -> Vec<(MotivoSaida, Decimal, ResultadoEmissao)> {
    r.eventos
        .iter()
        .filter_map(|e| match e {
            Evento::Saida {
                motivo,
                preco,
                resultado,
                ..
            } => Some((*motivo, *preco, resultado.clone())),
            _ => None,
        })
        .collect()
}

fn cancelamentos(r: &RelatorioCiclo) -> Vec<ResultadoCancelamento> {
    r.eventos
        .iter()
        .filter_map(|e| match e {
            Evento::CancelamentoStop { resultado, .. } => Some(resultado.clone()),
            _ => None,
        })
        .collect()
}

fn ignorados(r: &RelatorioCiclo) -> Vec<String> {
    r.eventos
        .iter()
        .filter_map(|e| match e {
            Evento::Ignorado { motivo, .. } => Some(motivo.clone()),
            _ => None,
        })
        .collect()
}

fn alertas(r: &RelatorioCiclo) -> Vec<String> {
    r.alertas.iter().map(|(_, a)| a.clone()).collect()
}

fn aceita(r: &ResultadoEmissao, estado: EstadoOrdem) -> bool {
    matches!(r, ResultadoEmissao::Aceita { estado: e, .. } if *e == estado)
}

fn did_de(r: &ResultadoEmissao) -> DecisionId {
    match r {
        ResultadoEmissao::Aceita { decision_id, .. }
        | ResultadoEmissao::Rejeitada { decision_id, .. }
        | ResultadoEmissao::Incerta { decision_id, .. }
        | ResultadoEmissao::NaoEnviada { decision_id, .. }
        | ResultadoEmissao::Bloqueada { decision_id }
        | ResultadoEmissao::Recusada { decision_id, .. }
        | ResultadoEmissao::JaExistia { decision_id, .. } => decision_id.clone(),
    }
}

fn posicoes(b: &Banco) -> Vec<PosicaoAberta> {
    b.posicoes_abertas(VENUE, Ambiente::Demo, "principal", Mercado::Futuros)
        .unwrap()
}

fn stops_na_corretora(f: &ExchangeFalsa) -> Vec<OrdemRemota> {
    f.ordens()
        .into_iter()
        .filter(|o| matches!(o.tipo, TipoOrdem::StopMercado { .. }))
        .collect()
}

// Capital 1000, risco 1 % e stop 3 %: nocional 333,33…; teto 25 % × 2 = 500. 333,33… / 107
// no passo 0,00001 (para baixo); stop 3 % abaixo de 107 (já no passo).
const QTD: &str = "3.11526";
const STOP: &str = "103.79";

/// Ciclo da entrada comprada a 107, com o stop na corretora aceito.
fn com_posicao_comprada() -> (ExchangeFalsa, Banco, ConfigRobo) {
    let f = falsa("107");
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida), "{r:?}");
    assert!(aceita(&stops(&r)[0].2, EstadoOrdem::Aberta), "{r:?}");
    (f, b, cfg)
}

#[test]
fn alavancagem_fora_do_mercado_e_recusada() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa("107");
    for (mercado, alav, ok) in [
        (Mercado::Spot, 1, true),
        (Mercado::Spot, 2, false),
        (Mercado::Futuros, 0, false),
        (Mercado::Futuros, 1, true),
        (Mercado::Futuros, 125, true),
        (Mercado::Futuros, 126, false),
    ] {
        let mut cfg = config();
        cfg.mercado = mercado;
        cfg.alavancagem = alav;
        assert_eq!(Robo::novo(cfg, &mut b, &f).is_ok(), ok, "{mercado} {alav}x");
    }
}

#[test]
fn entrada_comprada_prepara_o_simbolo_e_poe_o_stop_na_corretora() {
    let f = falsa("107");
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(f.chamadas(Metodo::PrepararFuturos), 1);
    assert!(r.alertas.is_empty(), "{:?}", r.alertas);
    let (qtd, protecao, res) = entrada(&r);
    assert_eq!(qtd, d(QTD));
    assert_eq!(
        protecao,
        Protecao {
            stop: d(STOP),
            alvo: None
        }
    );
    let did = did_de(&res);
    let g = b.intencao(&did).unwrap().unwrap();
    assert_eq!(g.intencao.mercado(), Mercado::Futuros);
    assert_eq!(g.intencao.lado(), LadoOrdem::Compra);
    assert!(!g.intencao.reduzir_apenas());
    // A reserva é a margem: valor ÷ alavancagem.
    assert_eq!(
        b.reserva(&did).unwrap().unwrap().valor,
        d(QTD) * d("107") / d("2")
    );
    let p = posicoes(&b);
    assert_eq!((p.len(), p[0].lado, p[0].qtd), (1, Lado::Comprado, d(QTD)));

    // Stop na corretora: STOP_MARKET de venda, reduceOnly, pela posição, no disparo gravado.
    let s = stops(&r);
    assert_eq!(s.len(), 1);
    assert_eq!((s[0].0, s[0].1), (d(QTD), d(STOP)));
    let stop = b.stop_da_entrada(&did).unwrap().unwrap();
    assert_eq!(stop.intencao.estado(), EstadoOrdem::Aberta);
    assert!(stop.intencao.reduzir_apenas());
    let o = stops_na_corretora(&f);
    assert_eq!(o.len(), 1);
    assert_eq!(
        (o[0].lado, o[0].qtd, o[0].tipo, o[0].mercado),
        (
            LadoOrdem::Venda,
            d(QTD),
            TipoOrdem::StopMercado { disparo: d(STOP) },
            Mercado::Futuros
        )
    );
    assert_eq!(&o[0].client_order_id, stop.intencao.client_order_id());

    // Ciclos seguintes: nada de novo, sem perguntar de novo a preparação, sem alerta.
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(r.eventos.is_empty(), "{:?}", r.eventos);
    assert!(r.alertas.is_empty(), "{:?}", r.alertas);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    assert_eq!(f.chamadas(Metodo::PrepararFuturos), 1);
}

#[test]
fn spot_nao_pede_preparacao_nem_stop_na_corretora() {
    let f = falsa("107");
    f.definir_conta("binance", "principal");
    let mut cfg = config();
    cfg.venue = "binance".into();
    cfg.mercado = Mercado::Spot;
    cfg.alavancagem = 1;
    let limites = LimitesVenue::da_config(&cfg.risco)
        .unwrap()
        .com_orcamento("USDT", d("1000"))
        .unwrap();
    cfg.politica = PoliticaRisco::nova(1).com_venue("binance", limites);
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida), "{r:?}");
    assert!(stops(&r).is_empty());
    assert_eq!(f.chamadas(Metodo::PrepararFuturos), 0);
    assert_eq!(f.chamadas(Metodo::PrecoMarcacao), 0);
    assert_eq!(f.chamadas(Metodo::Fundings), 0);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn cruzamento_de_baixa_abre_vendida_com_stop_acima_no_passo() {
    let f = falsa("107.3");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let (qtd, protecao, res) = entrada(&r);
    // 333,33… / 107,3 = 3,10655…; stop 107,3 × 1,03 = 110,519, para baixo no passo (perda
    // nunca maior que a do perfil).
    assert_eq!(qtd, d("3.10655"));
    assert_eq!(protecao.stop, d("110.51"));
    let did = did_de(&res);
    assert_eq!(
        b.intencao(&did).unwrap().unwrap().intencao.lado(),
        LadoOrdem::Venda
    );
    let p = posicoes(&b);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Vendido, d("3.10655")));
    let o = stops_na_corretora(&f);
    assert_eq!(
        (o[0].lado, o[0].qtd, o[0].tipo),
        (
            LadoOrdem::Compra,
            d("3.10655"),
            TipoOrdem::StopMercado {
                disparo: d("110.51")
            }
        )
    );
}

#[test]
fn stop_comprado_fora_do_passo_sobe_para_o_lado_da_entrada() {
    // 107,3 × 0,97 = 104,081 → 104,09.
    let f = falsa("107.3");
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&config(), &mut b, &f, depois(0));
    assert_eq!(entrada(&r).1.stop, d("104.09"));
    assert_eq!(stops(&r)[0].1, d("104.09"));
}

#[test]
fn stop_executado_na_corretora_fecha_a_posicao_sem_ordem_nova() {
    let (f, mut b, cfg) = com_posicao_comprada();
    assert_eq!(mover(&f, "103"), 1, "o stop dispara na corretora");
    f.definir_candles(&btc(), h1(), plana(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(posicoes(&b).is_empty(), "{:?}", posicoes(&b));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    assert!(r.alertas.is_empty(), "{:?}", r.alertas);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

#[test]
fn com_o_stop_aceito_a_vigia_local_nao_vende() {
    let (f, mut b, cfg) = com_posicao_comprada();
    // A corretora executou o stop, mas o robô ainda não soube (consultas e negócios falham):
    // a marcação abaixo do stop não vira venda local, que seria a segunda.
    mover(&f, "103");
    f.falhar_consultas(10).falhar_negocios(10);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn stop_recusado_alerta_a_cada_ciclo_e_a_vigia_local_fecha_pela_marcacao() {
    let f = falsa("107");
    f.programar(Comportamento::Aceitar)
        .programar(Comportamento::RejeitarPorFiltro);
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida));
    assert!(matches!(stops(&r)[0].2, ResultadoEmissao::Rejeitada { .. }));
    assert!(
        alertas(&r).iter().any(|a| a.contains("não aceito")),
        "{:?}",
        r.alertas
    );

    // Sem reenvio, alerta de novo, a vigia local continua.
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(stops(&r).is_empty());
    assert!(
        alertas(&r).iter().any(|a| a.contains("sem stop aceito")),
        "{:?}",
        r.alertas
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);

    // Só a marcação cai abaixo do stop (o último preço não): a vigia local vende, reduceOnly.
    f.definir_preco_marcacao(&btc(), d("103.5"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!((s[0].0, s[0].1), (MotivoSaida::Stop, d("103.5")));
    assert!(aceita(&s[0].2, EstadoOrdem::Preenchida));
    let g = b.intencao(&did_de(&s[0].2)).unwrap().unwrap();
    assert_eq!(g.intencao.lado(), LadoOrdem::Venda);
    assert!(g.intencao.reduzir_apenas());
    assert!(posicoes(&b).is_empty());
    // O stop recusado não é cancelado.
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

/// Caso G8 da revisão do R8.D3: a corretora aceita o stop, mas ele já vem `EXPIRADA`. Não conta
/// como protegido nem no ciclo do envio; o alerta sai ali e de novo no ciclo seguinte.
#[test]
fn stop_aceito_ja_expirado_alerta_no_proprio_ciclo_do_envio() {
    let f = falsa("107");
    f.programar(Comportamento::Aceitar)
        .programar(Comportamento::AceitarExpirada);
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida));
    assert!(aceita(&stops(&r)[0].2, EstadoOrdem::Expirada), "{r:?}");
    assert!(
        alertas(&r).iter().any(|a| a.contains("não aceito")),
        "{:?}",
        r.alertas
    );

    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(stops(&r).is_empty(), "nada é reenviado");
    assert!(
        alertas(&r).iter().any(|a| a.contains("sem stop aceito")),
        "{:?}",
        r.alertas
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn a_vigia_local_usa_a_marcacao_e_nao_o_ultimo_preco() {
    let f = falsa("107");
    f.programar(Comportamento::Aceitar)
        .programar(Comportamento::RejeitarPorFiltro);
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // Último preço abaixo do stop, marcação acima: nada.
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
}

#[test]
fn vendida_sai_pela_vigia_local_quando_a_marcacao_sobe() {
    let f = falsa("107.3");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    f.programar(Comportamento::Aceitar)
        .programar(Comportamento::RejeitarPorFiltro);
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_preco_marcacao(&btc(), d("110.4"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(saidas(&r).is_empty(), "abaixo do stop: {:?}", r.eventos);
    f.definir_preco_marcacao(&btc(), d("110.51"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, MotivoSaida::Stop);
    let g = b.intencao(&did_de(&s[0].2)).unwrap().unwrap();
    assert_eq!(g.intencao.lado(), LadoOrdem::Compra);
    assert!(g.intencao.reduzir_apenas());
    assert!(posicoes(&b).is_empty());
}

#[test]
fn alvo_vendido_e_local_pela_marcacao() {
    let f = falsa("100");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    let mut cfg = config();
    cfg.risco.take_profit_pct = Some(d("5"));
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(entrada(&r).1.alvo, Some(d("95")));
    mover(&f, "95.01");
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    mover(&f, "95");
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, MotivoSaida::Alvo);
    // Saída preenchida: o stop na corretora é cancelado.
    assert!(matches!(
        cancelamentos(&r)[..],
        [ResultadoCancelamento::Cancelada { .. }]
    ));
}

#[test]
fn saida_cancela_o_stop_so_pelo_id_dele_e_vira_a_mao() {
    let (f, mut b, cfg) = com_posicao_comprada();
    let manual = f.ordem_manual_aberta(&btc(), LadoOrdem::Venda, "LIMIT", d("1"), Some(d("150")));
    let stop_cid = stops_na_corretora(&f)[0].client_order_id.clone();
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));

    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, MotivoSaida::Cruzamento);
    assert!(aceita(&s[0].2, EstadoOrdem::Preenchida));
    let g = b.intencao(&did_de(&s[0].2)).unwrap().unwrap();
    assert!(g.intencao.reduzir_apenas());

    // Uma chamada de cancelamento, pelo id do stop; a ordem manual continua aberta.
    assert!(matches!(
        cancelamentos(&r)[..],
        [ResultadoCancelamento::Cancelada {
            estado: EstadoOrdem::Cancelada
        }]
    ));
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
    let o = f.ordens();
    let antigo = o.iter().find(|o| o.client_order_id == stop_cid).unwrap();
    assert_eq!(antigo.estado, EstadoRemoto::Cancelada);
    let abertas = f.ordens_abertas_da_conta(&btc()).unwrap();
    assert!(
        abertas
            .iter()
            .any(|o| o.client_order_id == manual.client_order_id),
        "{abertas:?}"
    );

    // Sem posição e com o filtro deixando, o mesmo cruzamento abre a vendida (como o Python),
    // com stop novo.
    let (_, _, res) = entrada(&r);
    assert!(aceita(&res, EstadoOrdem::Preenchida));
    let p = posicoes(&b);
    assert_eq!(p[0].lado, Lado::Vendido);
    let s = stops(&r);
    assert_eq!(s.len(), 1);
    assert!(aceita(&s[0].2, EstadoOrdem::Aberta));
    let vivos: Vec<_> = stops_na_corretora(&f)
        .into_iter()
        .filter(|o| o.estado.viva())
        .collect();
    assert_eq!(vivos.len(), 1);
    assert_eq!(vivos[0].lado, LadoOrdem::Compra);
}

#[test]
fn cancelamento_incerto_alerta_nao_repete_e_bloqueia_entrada_nova() {
    let (f, mut b, cfg) = com_posicao_comprada();
    f.programar_cancelamento(Cancelamento::Timeout);
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(aceita(&saidas(&r)[0].2, EstadoOrdem::Preenchida));
    assert!(matches!(
        cancelamentos(&r)[..],
        [ResultadoCancelamento::Incerta { .. }]
    ));
    assert!(
        alertas(&r).iter().any(|a| a.contains("não cancelado")),
        "{:?}",
        r.alertas
    );
    // O stop velho ainda pode executar: nenhuma vendida nova.
    assert!(!tem_entrada(&r), "{:?}", r.eventos);
    assert!(
        ignorados(&r).iter().any(|m| m.contains("stop anterior")),
        "{:?}",
        r.eventos
    );
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);

    // Candle seguinte com cruzamento de baixa: ainda bloqueado; nenhum cancelamento novo.
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(2)));
    let r = ciclo(&cfg, &mut b, &f, depois(2));
    assert!(!tem_entrada(&r), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
}

#[test]
fn entrada_parcial_so_ganha_stop_no_desfecho_pela_qtd_executada() {
    let f = falsa("107");
    f.programar(Comportamento::AceitarParcial { qtd: d("1") });
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let (_, _, res) = entrada(&r);
    assert!(aceita(&res, EstadoOrdem::Parcial), "{res:?}");
    assert!(stops(&r).is_empty(), "{:?}", r.eventos);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(stops(&r).is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);

    // A corretora expira o resto: no ciclo seguinte, stop pela parte executada.
    let entrada_cid = f.ordens()[0].client_order_id.clone();
    f.forcar_estado(&btc(), &entrada_cid, EstadoRemoto::Expirada)
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    let s = stops(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, d("1"));
    assert!(aceita(&s[0].2, EstadoOrdem::Aberta));
}

#[test]
fn preparacao_que_nao_bate_nao_entra_e_alerta() {
    for (limitar, isolada) in [(true, true), (false, false)] {
        let f = falsa("107");
        if limitar {
            f.limitar_alavancagem(&btc(), 1);
        }
        if !isolada {
            f.recusar_isolada(&btc());
        }
        let cfg = config();
        let mut b = Banco::em_memoria().unwrap();
        let r = ciclo(&cfg, &mut b, &f, depois(0));
        assert!(!tem_entrada(&r), "{:?}", r.eventos);
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
        assert!(
            alertas(&r)
                .iter()
                .any(|a| a.contains("não recebe entradas")),
            "{:?}",
            r.alertas
        );
        let gravado = if limitar { "isolada|1" } else { "cruzada|2" };
        assert_eq!(
            b.cursor("preparo_futuros|binance-futuros|Demo|principal|BTC/USDT")
                .unwrap()
                .as_deref(),
            Some(gravado)
        );
    }
}

#[test]
fn preparacao_que_falha_nao_entra_e_e_pedida_de_novo_na_proxima_entrada() {
    let f = falsa("107");
    f.falhar_preparos(1);
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(!tem_entrada(&r));
    assert!(
        alertas(&r).iter().any(|a| a.contains("preparação")),
        "{:?}",
        r.alertas
    );
    f.definir_candles(&btc(), h1(), alta(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida), "{r:?}");
    assert_eq!(f.chamadas(Metodo::PrepararFuturos), 2);
}

#[test]
fn preparacao_gravada_igual_ao_perfil_nao_e_pedida_de_novo() {
    let (f, mut b, cfg) = com_posicao_comprada();
    // Fecha pelo stop na corretora e cruza para cima de novo: entrada nova, sem preparar.
    mover(&f, "103");
    f.definir_candles(&btc(), h1(), plana(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    ciclo(&cfg, &mut b, &f, depois(1));
    mover(&f, "107");
    f.definir_candles(&btc(), h1(), alta(t0() + Duration::hours(2)));
    f.definir_agora(depois(2));
    let r = ciclo(&cfg, &mut b, &f, depois(2));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Preenchida), "{r:?}");
    assert_eq!(f.chamadas(Metodo::PrepararFuturos), 1);
}

#[test]
fn funding_novo_e_gravado_uma_vez_e_o_divergente_vira_alerta() {
    let (f, mut b, cfg) = com_posicao_comprada();
    f.definir_agora(depois(0) + Duration::minutes(5));
    let pago = f.cobrar_funding(&btc(), d("0.0001")).unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(r.fundings_novos, 1);
    assert!(r.fundings_divergentes.is_empty());
    assert_eq!(
        b.fundings(VENUE, Ambiente::Demo, "principal").unwrap(),
        vec![pago.clone()]
    );
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    assert_eq!(r.fundings_novos, 0);
    assert!(r.fundings_divergentes.is_empty());

    // O mesmo pagamento já gravado com outro valor: alerta; vale o gravado.
    f.definir_agora(depois(0) + Duration::minutes(25));
    let segundo = f.cobrar_funding(&btc(), d("0.0001")).unwrap();
    let outro = Funding {
        valor: segundo.valor + d("1"),
        ..segundo.clone()
    };
    b.registrar_funding(&outro).unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(30));
    assert_eq!(r.fundings_divergentes, vec![(segundo, outro.clone())]);
    assert!(
        b.fundings(VENUE, Ambiente::Demo, "principal")
            .unwrap()
            .contains(&outro)
    );
}

#[test]
fn funding_que_falha_fica_para_o_proximo_ciclo() {
    let (f, mut b, cfg) = com_posicao_comprada();
    f.definir_agora(depois(0) + Duration::minutes(5));
    f.cobrar_funding(&btc(), d("0.0001")).unwrap();
    f.falhar_fundings(1);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(r.fundings_novos, 0);
    assert!(
        ignorados(&r).iter().any(|m| m.contains("funding")),
        "{:?}",
        r.eventos
    );
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    assert_eq!(r.fundings_novos, 1);
}

#[test]
fn capital_de_futuros_e_carteira_mais_pnl_nao_realizado() {
    let (f, mut b, cfg) = com_posicao_comprada();
    f.definir_saldo("USDT", d("900"), d("100"));
    mover(&f, "110");
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(r.capital, Some(d("1000") + d(QTD) * d("3")));
}

#[test]
fn cruzamento_do_lado_da_posicao_nao_fecha_nem_abre() {
    // Comprada e novo cruzamento de alta; vendida e novo cruzamento de baixa.
    let (f, mut b, cfg) = com_posicao_comprada();
    f.definir_candles(&btc(), h1(), alta(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    assert!(!tem_entrada(&r), "{:?}", r.eventos);
    assert_eq!(posicoes(&b)[0].lado, Lado::Comprado);

    let f = falsa("107.3");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(1)));
    f.definir_agora(depois(1));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    assert_eq!(posicoes(&b)[0].lado, Lado::Vendido);
}

#[test]
fn capital_de_vendida_ganha_quando_a_marcacao_cai() {
    let f = falsa("107.3");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    mover(&f, "105");
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(r.capital, Some(d("1000") + d("3.10655") * d("2.3")));
}

#[test]
fn vendida_com_entrada_parcial_sai_pela_vigia_local() {
    // A entrada viva é de venda; a saída da vendida é de compra e não fica presa nela.
    let f = falsa("107.3");
    f.definir_candles(&btc(), h1(), baixa(t0()));
    f.programar(Comportamento::AceitarParcial { qtd: d("1") });
    let cfg = config();
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(aceita(&entrada(&r).2, EstadoOrdem::Parcial));
    f.definir_preco_marcacao(&btc(), d("110.51"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, MotivoSaida::Stop);
    assert!(aceita(&s[0].2, EstadoOrdem::Preenchida), "{:?}", s[0].2);
    let g = b.intencao(&did_de(&s[0].2)).unwrap().unwrap();
    assert_eq!(
        (g.intencao.lado(), g.intencao.qtd()),
        (LadoOrdem::Compra, d("1"))
    );
}

#[test]
fn alvo_fora_do_passo_vai_para_o_lado_da_entrada() {
    // 107,3 × 1,05 = 112,665 → 112,66 na comprada; 107,3 × 0,95 = 101,935 → 101,94 na vendida.
    let mut cfg = config();
    cfg.risco.take_profit_pct = Some(d("5"));
    for (candles, alvo) in [(alta(t0()), "112.66"), (baixa(t0()), "101.94")] {
        let f = falsa("107.3");
        f.definir_candles(&btc(), h1(), candles);
        let mut b = Banco::em_memoria().unwrap();
        let r = ciclo(&cfg, &mut b, &f, depois(0));
        assert_eq!(entrada(&r).1.alvo, Some(d(alvo)));
    }
}

#[test]
fn passo_de_preco_que_leva_o_stop_a_entrada_nao_entra() {
    // Passo 10: comprada a 107, stop 103,79 → 110; vendida a 101, stop 104,03 → 100.
    let mut grosso = regras();
    grosso.passo_preco = d("10");
    for (candles, preco) in [(alta(t0()), "107"), (baixa(t0()), "101")] {
        let f = falsa(preco);
        f.definir_regras(grosso.clone());
        f.definir_candles(&btc(), h1(), candles);
        let mut b = Banco::em_memoria().unwrap();
        let r = ciclo(&config(), &mut b, &f, depois(0));
        assert!(!tem_entrada(&r), "{preco}: {:?}", r.eventos);
        assert!(
            ignorados(&r).iter().any(|m| m.contains("passo de preço")),
            "{preco}: {:?}",
            r.eventos
        );
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
    }
}

#[test]
fn venda_manual_em_futuros_nao_vira_aviso_de_liberacao() {
    // A liberação de venda manual é do spot (R7b.D2).
    let (f, mut b, cfg) = com_posicao_comprada();
    f.negocio_manual_no_mercado(&btc(), LadoOrdem::Venda, d("1"), Mercado::Futuros)
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(r.negocios.fills_novos > 0, "{:?}", r.negocios);
    assert!(r.vendas_manuais.is_empty(), "{:?}", r.vendas_manuais);
}
