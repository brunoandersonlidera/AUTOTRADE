//! Laço do robô (R7.D1) com a corretora falsa e com a corretora paper: nada vai à rede.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use autotrade_armazenamento::{Banco, NovaReserva, Protecao, ResultadoConsulta};
use autotrade_dominio::config::{ConfigRisco, Timeframe};
use autotrade_dominio::{
    Ambiente, Candle, ClientOrderId, DateTime, Decimal, DecisionId, EstadoOrdem, Intencao,
    LadoOrdem, Mercado, NovaIntencao, Simbolo, TipoOrdem, Utc,
};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::{Comportamento, Exchange, ExchangeFalsa, Metodo, RegrasSimbolo};
use autotrade_motor::{
    ConfigRobo, CorretoraPaper, Evento, MotivoSaida, ParametrosPaper, RelatorioCiclo,
    ResultadoEmissao, Robo, VENUE_PAPER, saldos_do_razao,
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

/// Abertura do último candle da série de base.
fn t0() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 30, 10, 0, 0).unwrap()
}

/// Instante logo depois do fechamento do candle que abre em `t0 + h` horas.
fn depois(h: i64) -> DateTime<Utc> {
    t0() + Duration::hours(h + 1) + Duration::minutes(1)
}

/// 300 candles de 1h; o último abre em `ultimo_em`.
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

/// Queda longa e alta no último candle: cruzamento de alta só no fim.
fn alta(ultimo_em: DateTime<Utc>) -> Vec<Candle> {
    let mut c: Vec<Decimal> = (0..299).map(|i| Decimal::from(400 - i)).collect();
    c.push(d("150"));
    serie(ultimo_em, &c)
}

/// Subida longa e queda no último candle: cruzamento de baixa só no fim.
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

fn falsa() -> ExchangeFalsa {
    let f = ExchangeFalsa::nova();
    f.definir_conta("binance", "principal")
        .definir_regras(regras())
        .definir_preco(&btc(), d("107"))
        .definir_saldo("USDT", d("1000"), Decimal::ZERO)
        .definir_candles(&btc(), h1(), alta(t0()))
        .definir_agora(depois(0));
    f
}

fn politica(risco: &ConfigRisco, venue: &str, orcamento: Option<&str>) -> PoliticaRisco {
    let mut l = LimitesVenue::da_config(risco).unwrap();
    if let Some(o) = orcamento {
        l = l.com_orcamento("USDT", d(o)).unwrap();
    }
    PoliticaRisco::nova(1).com_venue(venue, l)
}

fn config(venue: &str) -> ConfigRobo {
    let risco = ConfigRisco::default();
    ConfigRobo {
        venue: venue.into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        pares: vec![btc()],
        moeda_cotacao: "USDT".into(),
        timeframe: h1(),
        estrategia: EmaCross::nova(2, 4, None).unwrap(),
        politica: politica(&risco, venue, Some("1000")),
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

fn entradas(r: &RelatorioCiclo) -> Vec<&Evento> {
    r.eventos
        .iter()
        .filter(|e| matches!(e, Evento::Entrada { .. }))
        .collect()
}

fn saidas(r: &RelatorioCiclo) -> Vec<(MotivoSaida, Decimal, &ResultadoEmissao)> {
    r.eventos
        .iter()
        .filter_map(|e| match e {
            Evento::Saida {
                motivo,
                qtd,
                resultado,
                ..
            } => Some((*motivo, *qtd, resultado)),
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

fn resultado_entrada(r: &RelatorioCiclo) -> &ResultadoEmissao {
    match entradas(r).first() {
        Some(Evento::Entrada { resultado, .. }) => resultado,
        _ => panic!("sem entrada: {:?}", r.eventos),
    }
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

fn posicoes(b: &Banco, venue: &str) -> Vec<autotrade_armazenamento::PosicaoAberta> {
    b.posicoes_abertas(venue, Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap()
}

// 250 / 107 = 2.336448598…, no passo 0.00001 (para baixo); stop 3 % abaixo de 107.
const QTD: &str = "2.33644";
const STOP: &str = "103.79";

#[test]
fn cruzamento_de_alta_abre_entrada_quantizada_com_stop_gravado() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(r.capital, Some(d("1000")));
    let Some(Evento::Entrada {
        qtd,
        preco,
        protecao,
        resultado,
        ..
    }) = entradas(&r).first().copied()
    else {
        panic!("{:?}", r.eventos)
    };
    assert_eq!((*qtd, *preco), (d(QTD), d("107")));
    assert_eq!(
        *protecao,
        Protecao {
            stop: d(STOP),
            alvo: None
        }
    );
    assert!(matches!(
        resultado,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    let did = did_de(resultado);
    let g = b.intencao(&did).unwrap().unwrap();
    assert_eq!(g.intencao.qtd(), d(QTD), "quantizada antes de gravar");
    assert_eq!(g.intencao.versao_politica(), "1");
    assert_eq!(b.protecao(&did).unwrap().unwrap().stop, d(STOP));
    assert_eq!(b.reserva(&did).unwrap().unwrap().valor, d(QTD) * d("107"));
    assert_eq!(
        b.base_do_dia("binance", Ambiente::Demo, "principal", depois(0), d("1"))
            .unwrap()
            .capital_inicio,
        d("1000")
    );
    let p = posicoes(&b, "binance");
    assert_eq!((p.len(), p[0].qtd), (1, d(QTD)));

    // mesmo candle: nada de novo
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(r.eventos.is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn sem_cruzamento_nada_e_decidido() {
    let f = falsa();
    f.definir_candles(&btc(), h1(), plana(t0()));
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&config("binance"), &mut b, &f, depois(0));
    assert!(r.eventos.is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
    assert_eq!(r.capital, Some(d("1000")));
}

#[test]
fn stop_e_conferido_a_cada_ciclo_antes_dos_sinais() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // preço acima do stop: nada
    f.definir_preco(&btc(), d("103.80"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(r.eventos.is_empty());
    // capital = cotação livre (a falsa não mexe no saldo) + posição ao preço de agora
    assert_eq!(r.capital, Some(d("1000") + d(QTD) * d("103.80")));
    // no stop: vende tudo, e no mesmo ciclo um sinal de alta novo não reentra (havia posição
    // quando o sinal foi lido? não: a saída vem antes e a posição sai da lista)
    f.definir_preco(&btc(), d("103.79"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!((s[0].0, s[0].1), (MotivoSaida::Stop, d(QTD)));
    assert!(matches!(
        s[0].2,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    assert!(posicoes(&b, "binance").is_empty());
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    let venda = f
        .ordens()
        .into_iter()
        .find(|o| o.lado == LadoOrdem::Venda)
        .unwrap();
    assert_eq!(venda.qtd, d(QTD));
    // sem posição, nada mais
    assert!(
        ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(15))
            .eventos
            .is_empty()
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn alvo_fecha_a_posicao() {
    let f = falsa();
    let mut cfg = config("binance");
    cfg.risco.take_profit_pct = Some(d("6"));
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let Some(Evento::Entrada { protecao, .. }) = entradas(&r).first().copied() else {
        panic!()
    };
    assert_eq!(protecao.alvo, Some(d("113.42")));
    f.definir_preco(&btc(), d("113.41"));
    assert!(saidas(&ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5))).is_empty());
    f.definir_preco(&btc(), d("113.42"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(saidas(&r)[0].0, MotivoSaida::Alvo);
    assert!(posicoes(&b, "binance").is_empty());
}

#[test]
fn cruzamento_de_baixa_fecha_e_nao_abre_vendido_no_spot() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(1)));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    let s = saidas(&r);
    assert_eq!(
        (s.len(), s[0].0, s[0].1),
        (1, MotivoSaida::Cruzamento, d(QTD))
    );
    assert!(entradas(&r).is_empty());
    // de novo baixa, sem posição: nada (spot não vende a descoberto)
    f.definir_candles(&btc(), h1(), baixa(t0() + Duration::hours(2)));
    let r = ciclo(&cfg, &mut b, &f, depois(2));
    assert!(r.eventos.is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn risco_recusa_dentro_da_transacao_e_nada_e_gravado() {
    // sem orçamento para USDT
    let f = falsa();
    let mut cfg = config("binance");
    cfg.politica = politica(&cfg.risco, "binance", None);
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let ResultadoEmissao::Recusada {
        decision_id,
        motivo,
    } = resultado_entrada(&r)
    else {
        panic!("{:?}", r.eventos)
    };
    assert!(motivo.contains("sem orçamento"), "{motivo}");
    assert!(b.intencao(decision_id).unwrap().is_none());
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);

    // perda diária: a base do dia é a do primeiro ciclo (1000); com 940 a entrada é recusada
    let f = falsa();
    f.definir_candles(&btc(), h1(), plana(t0()));
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_saldo("USDT", d("940"), Decimal::ZERO)
        .definir_candles(&btc(), h1(), alta(t0() + Duration::hours(1)));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    let ResultadoEmissao::Recusada { motivo, .. } = resultado_entrada(&r) else {
        panic!("{:?}", r.eventos)
    };
    assert!(motivo.contains("perda diária"), "{motivo}");
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn orcamento_conta_o_que_ja_esta_reservado() {
    let f = falsa();
    let mut cfg = config("binance");
    cfg.politica = politica(&cfg.risco, "binance", Some("300"));
    let eth = Simbolo::novo("ETH", "USDT").unwrap();
    cfg.pares = vec![btc(), eth.clone()];
    f.definir_regras(RegrasSimbolo {
        simbolo: eth.clone(),
        ..regras()
    })
    .definir_preco(&eth, d("107"))
    .definir_candles(&eth, h1(), alta(t0()));
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let e = entradas(&r);
    assert_eq!(e.len(), 2);
    let res: Vec<_> = e
        .iter()
        .map(|e| match e {
            Evento::Entrada { resultado, .. } => resultado,
            _ => unreachable!(),
        })
        .collect();
    assert!(matches!(res[0], ResultadoEmissao::Aceita { .. }), "{res:?}");
    // 250 já comprometidos + 250 > 300
    assert!(
        matches!(res[1], ResultadoEmissao::Recusada { motivo, .. } if motivo.contains("insuficiente")),
        "{res:?}"
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn reconciliacao_vem_antes_das_decisoes() {
    // a resposta da entrada se perde; no ciclo seguinte a reconciliação acha a ordem executada
    // e o stop daquele mesmo ciclo já enxerga a posição
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(matches!(
        resultado_entrada(&r),
        ResultadoEmissao::Incerta { .. }
    ));
    assert!(posicoes(&b, "binance").is_empty());
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.reconciliacao.fills_novos, 1);
    assert_eq!(saidas(&r)[0].0, MotivoSaida::Stop);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn entrada_incerta_bloqueia_nova_entrada_no_simbolo() {
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    f.falhar_consultas(100);
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_candles(&btc(), h1(), alta(t0() + Duration::hours(1)));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(
        matches!(resultado_entrada(&r), ResultadoEmissao::Bloqueada { .. }),
        "{:?}",
        r.eventos
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn saida_sem_desfecho_impede_outra_saida() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // a venda do stop fica incerta e a corretora não responde às consultas nem aos negócios
    f.programar(Comportamento::AceitarETimeout);
    f.falhar_consultas(100);
    f.falhar_negocios(100);
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(matches!(saidas(&r)[0].2, ResultadoEmissao::Incerta { .. }));
    // horas depois (outro candle, outra decisão): o stop ainda vale, mas não vende de novo
    let r = ciclo(&cfg, &mut b, &f, depois(3));
    assert!(saidas(&r).is_empty());
    assert!(
        ignorados(&r).iter().any(|m| m.contains("saída anterior")),
        "{:?}",
        r.eventos
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn saida_recusada_volta_so_como_decisao_do_candle_seguinte() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.programar(Comportamento::RejeitarPorFiltro);
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(matches!(
        saidas(&r)[0].2,
        ResultadoEmissao::Rejeitada { .. }
    ));
    // mesmo candle: a decisão já existe, nada é reenviado
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(matches!(
        saidas(&r)[0].2,
        ResultadoEmissao::JaExistia { .. }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    // candle seguinte: decisão nova
    let r = ciclo(&cfg, &mut b, &f, depois(1) + Duration::minutes(5));
    assert!(matches!(saidas(&r)[0].2, ResultadoEmissao::Aceita { .. }));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 3);
}

#[test]
fn queda_antes_de_gravar_o_candle_nao_reenvia() {
    // a entrada fica sem desfecho (resposta perdida, consultas falhando): sem posição, o candle
    // tratado de novo decide a mesma entrada, com o mesmo id
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    f.falhar_consultas(100);
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // simula a queda: o último candle visto volta a ser outro
    b.gravar_cursor(&cfg.chave_ultimo_candle(&btc()), "antes", depois(0))
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(1));
    assert!(
        matches!(resultado_entrada(&r), ResultadoEmissao::JaExistia { .. }),
        "{:?}",
        r.eventos
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

fn preparada(b: &mut Banco, dd: &str, cid: &str, criada_em: DateTime<Utc>, venue: &str) {
    let i = Intencao::nova(NovaIntencao {
        decision_id: DecisionId::novo(dd).unwrap(),
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("1"),
        reduzir_apenas: false,
        versao_politica: "1".into(),
        criada_em,
    })
    .unwrap();
    b.inserir_intencao(
        venue,
        &i,
        Some(&NovaReserva {
            ativo: "USDT".into(),
            valor: d("100"),
        }),
    )
    .unwrap();
}

#[test]
fn preparada_velha_e_descartada_e_libera_a_reserva() {
    let f = falsa();
    f.definir_candles(&btc(), h1(), plana(t0()));
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    let agora = depois(0);
    preparada(
        &mut b,
        "velha",
        "c-velha",
        agora - Duration::hours(3),
        "binance",
    );
    preparada(
        &mut b,
        "no-prazo",
        "c-prazo",
        agora - Duration::hours(2),
        "binance",
    );
    preparada(
        &mut b,
        "outra-venue",
        "c-outra",
        agora - Duration::hours(3),
        "paper",
    );
    let r = ciclo(&cfg, &mut b, &f, agora);
    let velha = DecisionId::novo("velha").unwrap();
    assert_eq!(r.descartadas, vec![velha.clone()]);
    let g = b.intencao(&velha).unwrap().unwrap();
    assert_eq!(g.intencao.estado(), EstadoOrdem::Cancelada);
    assert_eq!(b.reserva(&velha).unwrap().unwrap().estado, "LIBERADA");
    assert!(
        b.descarte(&velha)
            .unwrap()
            .unwrap()
            .0
            .contains("nada foi enviado")
    );
    for dd in ["no-prazo", "outra-venue"] {
        let g = b.intencao(&DecisionId::novo(dd).unwrap()).unwrap().unwrap();
        assert_eq!(g.intencao.estado(), EstadoOrdem::Preparada, "{dd}");
    }
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn sem_preco_sem_saldo_ou_sem_regras_nada_e_enviado() {
    // sem preço: o stop não é conferido, mas nada quebra
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.falhar_precos(1);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(saidas(&r).is_empty());
    assert!(ignorados(&r).iter().any(|m| m.contains("sem preço")));

    // sem saldos: capital desconhecido, a entrada não é decidida (e o candle é dado por visto)
    let f = falsa();
    f.falhar_saldos(1);
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(r.capital, None);
    assert!(entradas(&r).is_empty());
    assert!(
        ignorados(&r)
            .iter()
            .any(|m| m.contains("capital desconhecido"))
    );

    // sem regras do símbolo: não decide a quantidade
    let f = ExchangeFalsa::nova();
    f.definir_conta("binance", "principal")
        .definir_preco(&btc(), d("107"))
        .definir_saldo("USDT", d("1000"), Decimal::ZERO)
        .definir_candles(&btc(), h1(), alta(t0()));
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert!(entradas(&r).is_empty());
    assert!(ignorados(&r).iter().any(|m| m.contains("sem regras")));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn entrada_abaixo_do_minimo_nao_e_arredondada_para_cima() {
    let f = falsa();
    // 250 / 107 = 2.33… < mínimo 3: não compra 3 (aumentaria a exposição)
    f.definir_regras(RegrasSimbolo {
        qtd_minima: d("3"),
        ..regras()
    });
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&config("binance"), &mut b, &f, depois(0));
    assert!(entradas(&r).is_empty());
    assert!(ignorados(&r).iter().any(|m| m.contains("fora das regras")));
    // nocional: 2.33644 × 107 = 249.99 < 300
    f.definir_regras(RegrasSimbolo {
        nocional_minimo: d("300"),
        ..regras()
    })
    .definir_candles(&btc(), h1(), alta(t0() + Duration::hours(1)));
    let r = ciclo(&config("binance"), &mut b, &f, depois(1));
    assert!(entradas(&r).is_empty());
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn poeira_que_sobra_nao_vira_ordem() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // o mínimo do par sobe acima da posição: ela não é vendável e o laço não insiste
    f.definir_regras(RegrasSimbolo {
        qtd_minima: d("5"),
        ..regras()
    })
    .definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(saidas(&r).is_empty());
    assert!(ignorados(&r).iter().any(|m| m.contains("não vendável")));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn configuracao_invalida_e_recusada() {
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let mut cfg = config("binance");
    cfg.pares.push(Simbolo::novo("ETH", "BTC").unwrap());
    assert!(Robo::novo(cfg, &mut b, &f).is_err());
    let mut cfg = config("binance");
    cfg.prazo_preparada = Duration::zero();
    assert!(Robo::novo(cfg, &mut b, &f).is_err());
}

// --- paper -----------------------------------------------------------------------------------

fn paper(dados: ExchangeFalsa, usdt: &str) -> CorretoraPaper<ExchangeFalsa> {
    CorretoraPaper::nova(
        dados,
        ParametrosPaper {
            ambiente: Ambiente::Demo,
            conta: "principal".into(),
            taxa_pct: d("0.1"),
            slippage_pct: d("0.05"),
        },
        BTreeMap::from([("USDT".to_owned(), d(usdt))]),
    )
    .unwrap()
    .com_relogio(|| depois(0))
}

fn saldo(ex: &dyn Exchange, ativo: &str) -> Decimal {
    ex.saldos()
        .unwrap()
        .into_iter()
        .find(|s| s.ativo == ativo)
        .map_or(Decimal::ZERO, |s| s.livre)
}

#[test]
fn paper_executa_com_slippage_e_taxa_e_nada_vai_a_corretora() {
    let p = paper(falsa(), "1000");
    let cfg = config(VENUE_PAPER);
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &p, depois(0));
    assert!(matches!(
        resultado_entrada(&r),
        ResultadoEmissao::Aceita { .. }
    ));
    // compra a 107 × 1.0005; taxa 0,1 % do valor executado, em USDT
    let preco = d("107.0535");
    let valor = d(QTD) * preco;
    let taxa = valor * d("0.001");
    assert_eq!(saldo(&p, "BTC"), d(QTD));
    assert_eq!(saldo(&p, "USDT"), d("1000") - valor - taxa);
    let pos = posicoes(&b, VENUE_PAPER);
    assert_eq!((pos[0].qtd, pos[0].entrada), (d(QTD), preco));
    // o stop é o do preço de referência, como no Python
    assert_eq!(pos[0].protecao.unwrap().stop, d(STOP));

    // stop: vende a 100 × 0.9995
    p.dados().definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &p, depois(0) + Duration::minutes(5));
    assert_eq!(saidas(&r)[0].0, MotivoSaida::Stop);
    let venda = d(QTD) * d("99.95");
    let usdt = d("1000") - valor - taxa + venda - venda * d("0.001");
    assert_eq!(saldo(&p, "BTC"), Decimal::ZERO);
    assert_eq!(saldo(&p, "USDT"), usdt);
    assert!(posicoes(&b, VENUE_PAPER).is_empty());
    // nada foi enviado à corretora de onde vêm os dados
    assert_eq!(p.dados().chamadas(Metodo::CriarOrdem), 0);
    assert_eq!(p.dados().chamadas(Metodo::CancelarOrdem), 0);

    // reinício: os saldos saem do razão do banco
    let s = saldos_do_razao(&b, Ambiente::Demo, "principal", "USDT", d("1000")).unwrap();
    assert_eq!(s.get("USDT"), Some(&usdt));
    assert_eq!(s.get("BTC"), Some(&Decimal::ZERO));
    let outro = saldos_do_razao(&b, Ambiente::Demo, "outra", "USDT", d("1000")).unwrap();
    assert_eq!(outro, BTreeMap::from([("USDT".to_owned(), d("1000"))]));
}

#[test]
fn paper_recusa_sem_saldo_fora_das_regras_e_repetida() {
    use autotrade_exchange::{ErroEnvio, PedidoOrdem};
    let p = paper(falsa(), "100");
    let pedido = |cid: &str, lado, qtd: &str| PedidoOrdem {
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado,
        tipo: TipoOrdem::Mercado,
        qtd: d(qtd),
        reduzir_apenas: false,
    };
    let codigo = |r: Result<_, ErroEnvio>| match r {
        Err(ErroEnvio::Rejeitada { codigo, .. }) => codigo,
        o => panic!("{o:?}"),
    };
    // 1 × 107.0535 + taxa > 100
    assert_eq!(
        codigo(p.criar_ordem(&pedido("a", LadoOrdem::Compra, "1"))),
        -2010
    );
    assert_eq!(
        codigo(p.criar_ordem(&pedido("b", LadoOrdem::Venda, "0.1"))),
        -2010,
        "sem BTC"
    );
    assert_eq!(
        codigo(p.criar_ordem(&pedido("c", LadoOrdem::Compra, "0.000015"))),
        -1013
    );
    // fora do passo (0.00001), com nocional e saldo suficientes: LOT_SIZE, sem arredondar
    match p.criar_ordem(&pedido("c2", LadoOrdem::Compra, "0.500005")) {
        Err(ErroEnvio::Rejeitada {
            codigo: -1013,
            motivo,
        }) => {
            assert!(motivo.contains("LOT_SIZE"), "{motivo}")
        }
        o => panic!("{o:?}"),
    }
    assert_eq!(
        codigo(p.criar_ordem(&pedido("d", LadoOrdem::Compra, "0.01"))),
        -1013,
        "nocional 1.07 < 5"
    );
    assert_eq!(saldo(&p, "USDT"), d("100"), "nada mudou");
    let ok = p
        .criar_ordem(&pedido("e", LadoOrdem::Compra, "0.5"))
        .unwrap();
    assert_eq!(ok.fills[0].id_negocio, "e-1");
    assert_eq!(ok.fills[0].venue, VENUE_PAPER);
    assert_eq!(
        codigo(p.criar_ordem(&pedido("e", LadoOrdem::Compra, "0.1"))),
        -2010
    );
    let mut futuros = pedido("f", LadoOrdem::Compra, "0.1");
    futuros.mercado = Mercado::Futuros;
    assert_eq!(codigo(p.criar_ordem(&futuros)), 0);
    // consulta e negócios vêm da memória
    let o = p
        .consultar_ordem_por_client_id(&btc(), &ClientOrderId::novo("e").unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(o.qtd_executada, d("0.5"));
    assert!(
        p.consultar_ordem_por_client_id(&btc(), &ClientOrderId::novo("a").unwrap())
            .unwrap()
            .is_none()
    );
    assert_eq!(
        p.negocios(&btc(), &autotrade_exchange::Cursor::Inicio)
            .unwrap()
            .len(),
        1
    );
    assert!(p.ordens_abertas(&btc()).unwrap().is_empty());
    assert_eq!(p.dados().chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn venda_recusada_no_stop_segura_a_posicao_no_resto_do_ciclo() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // stop atingido e, no mesmo ciclo, candle novo com cruzamento de baixa: uma venda só
    f.programar(Comportamento::RejeitarPorFiltro);
    f.definir_preco(&btc(), d("100")).definir_candles(
        &btc(),
        h1(),
        baixa(t0() + Duration::hours(1)),
    );
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    let s = saidas(&r);
    assert_eq!(s.len(), 1, "{:?}", r.eventos);
    assert_eq!(s[0].0, MotivoSaida::Stop);
    assert!(matches!(s[0].2, ResultadoEmissao::Rejeitada { .. }));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    // a venda recusada não liberou a posição: um cruzamento de alta no mesmo ciclo não compra
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.programar(Comportamento::RejeitarPorFiltro);
    f.definir_preco(&btc(), d("100")).definir_candles(
        &btc(),
        h1(),
        alta(t0() + Duration::hours(1)),
    );
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(entradas(&r).is_empty(), "{:?}", r.eventos);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    // com a venda preenchida, o cruzamento de alta do mesmo ciclo entra (como o Python)
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    f.definir_preco(&btc(), d("100")).definir_candles(
        &btc(),
        h1(),
        alta(t0() + Duration::hours(1)),
    );
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert_eq!(saidas(&r).len(), 1);
    assert!(matches!(
        resultado_entrada(&r),
        ResultadoEmissao::Aceita { .. }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 3);
}

#[test]
fn maximo_de_posicoes_conta_abertas_e_entradas_pendentes() {
    let eth = Simbolo::novo("ETH", "USDT").unwrap();
    let sol = Simbolo::novo("SOL", "USDT").unwrap();
    let f = falsa();
    for s in [&eth, &sol] {
        f.definir_regras(RegrasSimbolo {
            simbolo: s.clone(),
            ..regras()
        })
        .definir_preco(s, d("107"))
        .definir_candles(s, h1(), plana(t0()));
    }
    let mut cfg = config("binance");
    cfg.risco.max_posicoes_abertas = 2;
    cfg.politica = politica(&cfg.risco, "binance", Some("100000"));
    cfg.pares = vec![btc(), eth.clone(), sol.clone()];
    let mut b = Banco::em_memoria().unwrap();
    // BTC: posição aberta
    ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(posicoes(&b, "binance").len(), 1);
    // ETH: entrada sem desfecho (resposta perdida, consultas falhando)
    f.programar(Comportamento::AceitarETimeout);
    f.falhar_consultas(100);
    f.definir_candles(&eth, h1(), alta(t0() + Duration::hours(1)));
    let r = ciclo(&cfg, &mut b, &f, depois(1));
    assert!(matches!(
        resultado_entrada(&r),
        ResultadoEmissao::Incerta { .. }
    ));
    // SOL: 1 aberta + 1 pendente = 2 de 2
    f.definir_candles(&sol, h1(), alta(t0() + Duration::hours(2)));
    let r = ciclo(&cfg, &mut b, &f, depois(2));
    let ResultadoEmissao::Recusada { motivo, .. } = resultado_entrada(&r) else {
        panic!("{:?}", r.eventos)
    };
    assert!(motivo.contains("máximo de posições: 2 de 2"), "{motivo}");
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn emitir_entrada_exige_finalidade_de_entrada_e_reserva() {
    use autotrade_motor::{Decisao, Finalidade, PedidoEmissao, emitir_entrada};
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let mut pedido = PedidoEmissao {
        decisao: Decisao {
            ambiente: Ambiente::Demo,
            conta: "principal".into(),
            mercado: Mercado::Spot,
            simbolo: btc(),
            candle_em: t0(),
            lado: LadoOrdem::Compra,
            finalidade: Finalidade::Saida,
        },
        tipo: TipoOrdem::Mercado,
        qtd: d("1"),
        reduzir_apenas: false,
        versao_politica: "1".into(),
        reserva: Some(NovaReserva {
            ativo: "USDT".into(),
            valor: d("107"),
        }),
    };
    let p = Protecao {
        stop: d("100"),
        alvo: None,
    };
    let ok = |_: &autotrade_armazenamento::ExposicaoReservada| Ok::<(), String>(());
    assert!(emitir_entrada(&mut b, &f, "binance", &pedido, &p, ok, depois(0)).is_err());
    pedido.decisao.finalidade = Finalidade::Entrada;
    pedido.reserva = None;
    assert!(emitir_entrada(&mut b, &f, "binance", &pedido, &p, ok, depois(0)).is_err());
    assert_eq!(b.total_tentativas_envio().unwrap(), 0);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

// --- R7.D2: fills, taxa em terceiro ativo e desfecho de ordens vivas --------------------------

/// Entrada de 2 BTC a 10 USDT com reserva de 20, emitida direto (sem o laço).
fn entrada_de_2(f: &ExchangeFalsa, b: &mut Banco, c: Comportamento) -> (DecisionId, ClientOrderId) {
    use autotrade_motor::{Decisao, Finalidade, PedidoEmissao, emitir};
    f.definir_preco(&btc(), d("10"));
    f.programar(c);
    let pedido = PedidoEmissao {
        decisao: Decisao {
            ambiente: Ambiente::Demo,
            conta: "principal".into(),
            mercado: Mercado::Spot,
            simbolo: btc(),
            candle_em: t0(),
            lado: LadoOrdem::Compra,
            finalidade: Finalidade::Entrada,
        },
        tipo: TipoOrdem::Mercado,
        qtd: d("2"),
        reduzir_apenas: false,
        versao_politica: "1".into(),
        reserva: Some(NovaReserva {
            ativo: "USDT".into(),
            valor: d("20"),
        }),
    };
    let r = emitir(b, f, "binance", &pedido, depois(0)).unwrap();
    let did = did_de(&r);
    let cid = b
        .intencao(&did)
        .unwrap()
        .unwrap()
        .intencao
        .client_order_id()
        .clone();
    (did, cid)
}

fn estado(b: &Banco, did: &DecisionId) -> EstadoOrdem {
    b.intencao(did).unwrap().unwrap().intencao.estado()
}

fn acompanhar(
    b: &mut Banco,
    f: &ExchangeFalsa,
    min: i64,
) -> autotrade_motor::RelatorioReconciliacao {
    autotrade_motor::acompanhar(b, f, "binance", depois(0) + Duration::minutes(min)).unwrap()
}

#[test]
fn compra_parcial_seguida_de_cancelamento_conserva_o_executado() {
    // SPEC-003 R9: reserva 20, fill 0,5 × 10 = 5, cancelamento → libera 15
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let (did, cid) = entrada_de_2(&f, &mut b, Comportamento::AceitarParcial { qtd: d("0.5") });
    assert_eq!(estado(&b, &did), EstadoOrdem::Parcial);
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Cancelada)
        .unwrap();
    let r = acompanhar(&mut b, &f, 1);
    assert_eq!(r.itens[0].depois, EstadoOrdem::Cancelada);
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!((res.convertido, res.liberado), (d("5"), d("15")));
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "BTC")
            .unwrap(),
        d("0.5")
    );
    let p = posicoes(&b, "binance");
    assert_eq!(p[0].qtd, d("0.5"), "o executado é a posição");
    // cancelada é final: não é mais consultada; nada foi criado nem cancelado pelo robô
    let consultas = f.chamadas(Metodo::ConsultarOrdem);
    assert!(acompanhar(&mut b, &f, 2).itens.is_empty());
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), consultas);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

#[test]
fn fill_depois_da_resposta_e_gravado_uma_vez_e_leva_a_preenchida() {
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let (did, cid) = entrada_de_2(&f, &mut b, Comportamento::AceitarParcial { qtd: d("0.5") });
    // sem novidade: continua PARCIAL, consulta gravada
    let r = acompanhar(&mut b, &f, 1);
    assert_eq!(
        (r.itens[0].depois, r.fills_novos),
        (EstadoOrdem::Parcial, 0)
    );
    f.preencher(&btc(), &cid, d("1.5")).unwrap();
    let r = acompanhar(&mut b, &f, 2);
    assert_eq!(
        (r.itens[0].depois, r.fills_novos),
        (EstadoOrdem::Preenchida, 1)
    );
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!((res.convertido, res.liberado), (d("20"), d("0")));
    assert_eq!(b.total_fills().unwrap(), 2);
    assert_eq!(b.consultas(&did).unwrap().len(), 2);
    assert!(acompanhar(&mut b, &f, 3).itens.is_empty());
    assert_eq!(b.total_fills().unwrap(), 2);
}

#[test]
fn estado_final_sem_os_fills_gravados_fica_parcial() {
    // acompanhamento: a corretora já mostra PREENCHIDA, mas a leitura dos negócios falha
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let (did, cid) = entrada_de_2(&f, &mut b, Comportamento::AceitarParcial { qtd: d("0.5") });
    f.preencher(&btc(), &cid, d("1.5")).unwrap();
    f.falhar_negocios(1);
    let r = acompanhar(&mut b, &f, 1);
    assert_eq!(r.itens[0].depois, EstadoOrdem::Parcial);
    assert_eq!(b.reserva(&did).unwrap().unwrap().estado, "ATIVA");
    let r = acompanhar(&mut b, &f, 2);
    assert_eq!(
        (r.itens[0].depois, r.fills_novos),
        (EstadoOrdem::Preenchida, 1)
    );

    // reconciliação: resposta perdida de uma ordem parcial que depois foi cancelada, e a
    // leitura dos negócios falha. Sem os fills, CANCELADA liberaria os 20 e perderia o 0,5.
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let (did, cid) = entrada_de_2(
        &f,
        &mut b,
        Comportamento::AceitarParcialETimeout { qtd: d("0.5") },
    );
    assert_eq!(estado(&b, &did), EstadoOrdem::Incerta);
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Cancelada)
        .unwrap();
    f.falhar_negocios(1);
    let cfg = config("binance");
    let p = cfg.reconciliacao;
    autotrade_motor::reconciliar(&mut b, &f, "binance", &p, depois(0) + Duration::minutes(1))
        .unwrap();
    assert_eq!(estado(&b, &did), EstadoOrdem::Parcial);
    assert_eq!(b.reserva(&did).unwrap().unwrap().estado, "ATIVA");
    let r = acompanhar(&mut b, &f, 2);
    assert_eq!(
        (r.itens[0].depois, r.fills_novos),
        (EstadoOrdem::Cancelada, 1)
    );
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!((res.convertido, res.liberado), (d("5"), d("15")));
}

#[test]
fn acompanhamento_sem_prova_nao_muda_nada() {
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let (did, cid) = entrada_de_2(&f, &mut b, Comportamento::AceitarParcial { qtd: d("0.5") });
    f.falhar_consultas(1);
    assert_eq!(
        acompanhar(&mut b, &f, 1).itens[0].depois,
        EstadoOrdem::Parcial
    );
    f.ocultar_consultas(1);
    assert_eq!(
        acompanhar(&mut b, &f, 2).itens[0].depois,
        EstadoOrdem::Parcial
    );
    // a corretora mostra um estado sem transição a partir de PARCIAL
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Rejeitada)
        .unwrap();
    assert_eq!(
        acompanhar(&mut b, &f, 3).itens[0].depois,
        EstadoOrdem::Parcial
    );
    let c = b.consultas(&did).unwrap();
    assert_eq!(c.len(), 3);
    assert_eq!(
        c.iter().map(|c| c.resultado).collect::<Vec<_>>(),
        [
            ResultadoConsulta::Falhou,
            ResultadoConsulta::NaoEncontrada,
            ResultadoConsulta::Falhou
        ]
    );
    assert_eq!(b.reserva(&did).unwrap().unwrap().estado, "ATIVA");
    // limite de taxa interrompe
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Parcial)
        .unwrap();
    f.limitar_consultas(1);
    assert!(acompanhar(&mut b, &f, 4).interrompido);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

#[test]
fn entrada_parcial_que_expira_fica_como_posicao_do_executado() {
    let f = falsa();
    f.programar(Comportamento::AceitarParcial { qtd: d("1") });
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    let did = did_de(resultado_entrada(&r));
    assert_eq!(estado(&b, &did), EstadoOrdem::Parcial);
    let cid = b
        .intencao(&did)
        .unwrap()
        .unwrap()
        .intencao
        .client_order_id()
        .clone();
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Expirada)
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.acompanhamento.itens[0].depois, EstadoOrdem::Expirada);
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!(res.convertido, d("107"), "1 de 2.33644: a parte executada");
    assert_eq!(res.liberado, res.valor - d("107"));
    // a posição é o 1 executado, protegida pelo stop da entrada
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    let s = saidas(&r);
    assert_eq!((s[0].0, s[0].1), (MotivoSaida::Stop, d("1")));
}

#[test]
fn taxa_em_terceiro_ativo_e_lancamento_proprio_e_nao_mexe_na_posicao() {
    let f = falsa();
    f.definir_taxa(d("0.001")).definir_ativo_taxa("BNB");
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    let valor = d(QTD) * d("107");
    let saldo = |b: &Banco, a: &str| {
        b.saldo_lancado("binance", Ambiente::Demo, "principal", a)
            .unwrap()
    };
    assert_eq!(saldo(&b, "BTC"), d(QTD));
    assert_eq!(saldo(&b, "USDT"), -valor, "a taxa não sai da cotação");
    assert_eq!(saldo(&b, "BNB"), -(valor * d("0.001")));
    let taxas: Vec<_> = b
        .lancamentos()
        .unwrap()
        .into_iter()
        .filter(|l| l.motivo == "taxa")
        .collect();
    assert_eq!(taxas.len(), 1);
    assert_eq!(taxas[0].ativo, "BNB");
    assert_eq!(posicoes(&b, "binance")[0].qtd, d(QTD));
    // a venda é da posição inteira
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(saidas(&r)[0].1, d(QTD));
}

#[test]
fn taxa_no_ativo_base_reduz_o_que_se_pode_vender() {
    let f = falsa();
    f.definir_taxa(d("0.001")).definir_ativo_taxa("BTC");
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // comissão = 2.33644 × 107 × 0,001 = 0.25000…, cobrada em "BTC" pela falsa (só o ativo
    // muda): a posição é o comprado menos ela, e a venda é quantizada para baixo
    let comissao = d(QTD) * d("107") * d("0.001");
    let liquida = d(QTD) - comissao;
    let p = posicoes(&b, "binance");
    assert_eq!(p[0].qtd, liquida);
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    let s = saidas(&r);
    let passo = d("0.00001");
    assert_eq!(s[0].1, (liquida / passo).floor() * passo);
    assert!(s[0].1 < liquida);
}

#[test]
fn ordem_aberta_e_acompanhada_ate_preencher_e_so_na_sua_venue() {
    use autotrade_motor::{Decisao, Finalidade, PedidoEmissao, emitir};
    let f = falsa();
    let mut b = Banco::em_memoria().unwrap();
    let pedido = PedidoEmissao {
        decisao: Decisao {
            ambiente: Ambiente::Demo,
            conta: "principal".into(),
            mercado: Mercado::Futuros,
            simbolo: btc(),
            candle_em: t0(),
            lado: LadoOrdem::Venda,
            finalidade: Finalidade::Stop,
        },
        tipo: TipoOrdem::StopMercado { disparo: d("100") },
        qtd: d("1"),
        reduzir_apenas: true,
        versao_politica: "1".into(),
        reserva: None,
    };
    // stop na corretora (futuros, reduzir_apenas): a falsa o deixa ABERTA. A conta tem a
    // posição comprada que ele fecha (reduceOnly, R8.D2).
    f.definir_posicao_futuros(&btc(), d("1"), d("100"));
    let r = emitir(&mut b, &f, "binance", &pedido, depois(0)).unwrap();
    let did = did_de(&r);
    assert_eq!(estado(&b, &did), EstadoOrdem::Aberta);
    let cid = b
        .intencao(&did)
        .unwrap()
        .unwrap()
        .intencao
        .client_order_id()
        .clone();
    // outra venue: não é desta conta de corretora
    let r = autotrade_motor::acompanhar(&mut b, &f, "paper", depois(0)).unwrap();
    assert!(r.itens.is_empty());
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 0);
    assert_eq!(
        acompanhar(&mut b, &f, 1).itens[0].depois,
        EstadoOrdem::Aberta
    );
    f.preencher(&btc(), &cid, d("1")).unwrap();
    let r = acompanhar(&mut b, &f, 2);
    assert_eq!(
        (r.itens[0].depois, r.fills_novos),
        (EstadoOrdem::Preenchida, 1)
    );
}

// --- leitura contínua dos negócios (R7b.D1) ---------------------------------------------------

fn eth() -> Simbolo {
    Simbolo::novo("ETH", "USDT").unwrap()
}

/// Falsa com BTC e ETH em alta: o primeiro ciclo abre posição nos dois.
fn falsa_dois() -> ExchangeFalsa {
    let f = falsa();
    f.definir_regras(RegrasSimbolo {
        simbolo: eth(),
        ..regras()
    })
    .definir_preco(&eth(), d("107"))
    .definir_candles(&eth(), h1(), alta(t0()));
    f
}

fn manuais(b: &Banco, cid: &ClientOrderId) -> Vec<autotrade_dominio::Fill> {
    b.fills_da_ordem("binance", Ambiente::Demo, "principal", Mercado::Spot, cid)
        .unwrap()
}

#[test]
fn venda_manual_e_lida_a_cada_ciclo_e_nao_muda_a_posicao_do_robo() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    let manual = f
        .negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    let ordens = f.chamadas(Metodo::CriarOrdem);

    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.negocios.fills_novos, 1, "{:?}", r.negocios);
    assert!(r.negocios.falhas.is_empty() && !r.negocios.interrompido);
    assert_eq!(manuais(&b, &manual.client_order_id), vec![manual.clone()]);
    let p = posicoes(&b, "binance");
    assert_eq!((p.len(), p[0].qtd), (1, d(QTD)), "manual não é do robô");
    assert!(r.divergencias.is_empty());
    assert_eq!(f.chamadas(Metodo::CriarOrdem), ordens, "ler não cria ordem");

    // o cursor andou: o mesmo negócio não volta como novo
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(r.negocios.fills_novos, 0);
    let manual2 = f
        .negocio_manual(&btc(), LadoOrdem::Venda, d("0.25"))
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(15));
    assert_eq!(r.negocios.fills_novos, 1);
    assert_eq!(manuais(&b, &manual2.client_order_id).len(), 1);
}

#[test]
fn so_le_os_simbolos_com_posicao_do_robo() {
    let f = falsa();
    f.definir_candles(&btc(), h1(), plana(t0()));
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    let manual = f
        .negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(r.negocios, Default::default());
    assert_eq!(f.chamadas(Metodo::Negocios), 0, "sem posição, nada é lido");
    assert!(manuais(&b, &manual.client_order_id).is_empty());

    // com posição em BTC e ETH nos pares sem posição: uma leitura por ciclo, a de BTC
    let f = falsa();
    let mut cfg = config("binance");
    cfg.pares = vec![btc(), eth()];
    f.definir_preco(&eth(), d("50"));
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(posicoes(&b, "binance").len(), 1);
    let antes = f.chamadas(Metodo::Negocios);
    ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(f.chamadas(Metodo::Negocios) - antes, 1);
}

#[test]
fn negocio_repetido_com_outros_valores_vira_alerta_no_ciclo() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    let manual = f
        .negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    // o banco já tinha o mesmo negócio com outra quantidade
    let gravado = autotrade_dominio::Fill {
        qtd: d("0.4"),
        ..manual.clone()
    };
    assert!(b.registrar_fill(&gravado).unwrap());

    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.negocios.fills_novos, 0);
    assert_eq!(r.divergencias.len(), 1, "{:?}", r.divergencias);
    let dv = &r.divergencias[0];
    assert_eq!((dv.id_negocio.as_str(), &dv.simbolo), ("f-2", &btc()));
    assert_eq!((dv.gravado.qtd, dv.recebido.qtd), (d("0.4"), d("0.5")));
    assert_eq!(
        manuais(&b, &manual.client_order_id),
        vec![gravado],
        "vale o gravado"
    );

    // o alerta é do ciclo em que apareceu
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(r.divergencias.is_empty());
    assert_eq!(b.total_divergencias_fill().unwrap(), 1);
}

#[test]
fn limite_de_taxa_interrompe_a_leitura_e_outra_falha_nao() {
    let f = falsa_dois();
    let mut cfg = config("binance");
    cfg.pares = vec![btc(), eth()];
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(posicoes(&b, "binance").len(), 2);
    let manual = f
        .negocio_manual(&eth(), LadoOrdem::Venda, d("0.5"))
        .unwrap();

    // limite no primeiro símbolo: o segundo nem é lido
    f.limitar_negocios(1);
    let antes = f.chamadas(Metodo::Negocios);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(f.chamadas(Metodo::Negocios) - antes, 1);
    assert!(r.negocios.interrompido);
    assert_eq!(r.negocios.falhas.len(), 1);
    assert_eq!(r.negocios.falhas[0].0, btc());
    assert!(manuais(&b, &manual.client_order_id).is_empty());

    // outra falha no primeiro: o segundo é lido no mesmo ciclo
    f.falhar_negocios(1);
    let antes = f.chamadas(Metodo::Negocios);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(f.chamadas(Metodo::Negocios) - antes, 2);
    assert!(!r.negocios.interrompido);
    assert_eq!(r.negocios.falhas.len(), 1);
    assert_eq!(r.negocios.fills_novos, 1);
    assert_eq!(manuais(&b, &manual.client_order_id), vec![manual]);
}

#[test]
fn venda_incerta_cujo_negocio_aparece_na_leitura_zera_a_posicao_sem_vender_de_novo() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // a venda do stop executa, mas a resposta se perde e as consultas da ordem falham
    f.programar(Comportamento::AceitarETimeout);
    f.falhar_consultas(100);
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(matches!(saidas(&r)[0].2, ResultadoEmissao::Incerta { .. }));
    // a leitura contínua acha o negócio da venda do robô: a posição zera, nada é vendido
    let r = ciclo(&cfg, &mut b, &f, depois(3));
    assert_eq!(r.negocios.fills_novos, 1, "{:?}", r.negocios);
    assert!(saidas(&r).is_empty(), "{:?}", r.eventos);
    assert!(posicoes(&b, "binance").is_empty());
    // a posição é relida depois da leitura: o capital do ciclo já não conta o que foi vendido
    assert_eq!(r.capital, Some(d("1000")));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

#[test]
fn negocio_de_outra_venue_conta_ambiente_ou_mercado_nao_e_gravado() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    let antes = b.total_fills().unwrap();
    f.definir_conta("outra", "principal");
    f.negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    f.definir_conta("binance", "outra");
    f.negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    f.definir_conta("binance", "principal");
    f.definir_ambiente(Ambiente::Producao);
    f.negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    f.definir_ambiente(Ambiente::Demo);
    f.negocio_manual_no_mercado(&btc(), LadoOrdem::Venda, d("0.5"), Mercado::Futuros)
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.negocios.fills_novos, 0);
    assert_eq!(b.total_fills().unwrap(), antes);
}

// --- ordens manuais abertas e liberação de venda manual (R7b.D2) ------------------------------

#[test]
fn ordem_manual_aberta_vira_alerta_e_o_robo_nao_mexe_nela() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    // a venda do stop fica PARCIAL: é ordem viva do robô e não é alerta
    f.programar(Comportamento::AceitarParcial { qtd: d("1") });
    f.definir_preco(&btc(), d("100"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(saidas(&r).len(), 1);
    let m = f.ordem_manual_aberta(&btc(), LadoOrdem::Venda, "LIMIT", d("0.5"), Some(d("120")));
    // símbolo sem posição do robô não é lido
    f.ordem_manual_aberta(&eth(), LadoOrdem::Venda, "LIMIT", d("1"), Some(d("9")));
    let (criadas, canceladas) = (
        f.chamadas(Metodo::CriarOrdem),
        f.chamadas(Metodo::CancelarOrdem),
    );

    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(
        r.negocios.ordens_manuais,
        vec![m.clone()],
        "{:?}",
        r.negocios
    );
    assert!(r.negocios.falhas.is_empty());
    assert_eq!(f.chamadas(Metodo::CriarOrdem), criadas);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), canceladas);
    // o alerta se repete enquanto a ordem estiver aberta
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(15));
    assert_eq!(r.negocios.ordens_manuais, vec![m.clone()]);
    f.fechar_ordem_manual(&m.client_order_id);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(20));
    assert!(r.negocios.ordens_manuais.is_empty());
}

#[test]
fn falha_nas_ordens_abertas_e_anotada_e_so_o_limite_interrompe() {
    let f = falsa_dois();
    let mut cfg = config("binance");
    cfg.pares = vec![btc(), eth()];
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    assert_eq!(posicoes(&b, "binance").len(), 2);
    let m = f.ordem_manual_aberta(&eth(), LadoOrdem::Venda, "LIMIT", d("1"), Some(d("200")));

    f.limitar_ordens_abertas(1);
    let antes = f.chamadas(Metodo::Negocios);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert!(r.negocios.interrompido);
    assert_eq!(r.negocios.falhas.len(), 1);
    assert_eq!(r.negocios.falhas[0].0, btc());
    assert!(
        r.negocios.falhas[0].1.starts_with("ordens abertas: "),
        "{:?}",
        r.negocios
    );
    assert_eq!(f.chamadas(Metodo::Negocios) - antes, 1, "ETH nem é lido");
    assert!(r.negocios.ordens_manuais.is_empty());

    f.falhar_ordens_abertas(1);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert!(!r.negocios.interrompido);
    assert_eq!(r.negocios.falhas.len(), 1);
    assert_eq!(r.negocios.ordens_manuais, vec![m]);

    // negócios falhando não impedem ler as ordens abertas do mesmo símbolo
    f.falhar_negocios(2);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(15));
    assert_eq!(r.negocios.falhas.len(), 2);
    assert!(
        r.negocios
            .falhas
            .iter()
            .all(|(_, e)| e.starts_with("negócios: "))
    );
    assert_eq!(r.negocios.ordens_manuais.len(), 1);
}

#[test]
fn venda_manual_e_avisada_ate_liberar_e_a_venda_do_stop_respeita_a_liberacao() {
    let f = falsa();
    let cfg = config("binance");
    let mut b = Banco::em_memoria().unwrap();
    ciclo(&cfg, &mut b, &f, depois(0));
    assert!(
        ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(1))
            .vendas_manuais
            .is_empty()
    );
    f.negocio_manual(&btc(), LadoOrdem::Venda, d("0.5"))
        .unwrap();
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(5));
    assert_eq!(r.vendas_manuais, vec![(btc(), d("0.5"))]);
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(10));
    assert_eq!(
        r.vendas_manuais,
        vec![(btc(), d("0.5"))],
        "avisa até liberar"
    );

    let l = b
        .liberar_venda_manual(
            &autotrade_armazenamento::PedidoLiberacao {
                venue: "binance".into(),
                ambiente: Ambiente::Demo,
                conta: "principal".into(),
                mercado: Mercado::Spot,
                simbolo: btc(),
                qtd: d("0.5"),
                autor: "operador".into(),
                motivo: "vendi no app".into(),
            },
            depois(0) + Duration::minutes(11),
        )
        .unwrap();
    assert_eq!(l.orcamento_devolvido, d("0.5") * d("107"));
    let resto = d(QTD) - d("0.5");
    assert_eq!(posicoes(&b, "binance")[0].qtd, resto);

    // o stop vende só o que ainda é do robô
    f.definir_preco(&btc(), d("103.79"));
    let r = ciclo(&cfg, &mut b, &f, depois(0) + Duration::minutes(15));
    assert!(r.vendas_manuais.is_empty());
    let s = saidas(&r);
    assert_eq!((s.len(), s[0].0, s[0].1), (1, MotivoSaida::Stop, resto));
    assert!(posicoes(&b, "binance").is_empty());
}
