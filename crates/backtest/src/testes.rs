//! Testes com candles montados à mão (R3.D1). Os casos de stop e alvo no mesmo candle e de alvo
//! no gap não existem nos dados de paridade (revisão R0.D4) e ficam cobertos aqui.

use super::*;
use autotrade_dominio::config::Timeframe;
use std::str::FromStr;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn hora(i: usize) -> DateTime<Utc> {
    let inicio: DateTime<Utc> = "2026-01-01T00:00:00Z".parse().unwrap();
    inicio + Timeframe::novo("1h").unwrap().duracao() * i as i32
}

/// Candle fechado de 1h no índice `i` com (abertura, máxima, mínima, fechamento).
fn k(i: usize, o: &str, h: &str, l: &str, c: &str) -> Candle {
    Candle::novo(hora(i), hora(i + 1), d(o), d(h), d(l), d(c), d("1"), true).unwrap()
}

/// Candle parado em `p`.
fn parado(i: usize, p: &str) -> Candle {
    k(i, p, p, p, p)
}

const NADA: SaidaSinal = SaidaSinal {
    sinal: Sinal::Nada,
    permite_long: true,
    permite_short: true,
};
const COMPRA: SaidaSinal = SaidaSinal {
    sinal: Sinal::Compra,
    ..NADA
};
const VENDA: SaidaSinal = SaidaSinal {
    sinal: Sinal::Venda,
    ..NADA
};

/// Sem taxa nem slippage, para os preços de saída ficarem legíveis. Stop 3 %, alvo 6 %.
fn sem_custos(mercado: Mercado) -> Parametros {
    let risco = ConfigRisco {
        take_profit_pct: Some(d("6")),
        ..ConfigRisco::default()
    };
    Parametros {
        mercado,
        risco,
        alavancagem: Decimal::ONE,
        taxa_pct: Decimal::ZERO,
        slippage_pct: Decimal::ZERO,
        capital_inicial: d("1000"),
    }
}

fn rodar_sim(candles: &[Candle], sinais: &[SaidaSinal], p: &Parametros) -> Resultado {
    simular(candles, sinais, p, "TESTE/USDT").unwrap()
}

fn unica(r: &Resultado) -> &Operacao {
    assert_eq!(
        r.operacoes.len(),
        1,
        "esperava uma operação: {:?}",
        r.operacoes
    );
    &r.operacoes[0]
}

// ---------- testes obrigatórios (frentes-rust R3.D1, revisão R0.D4) ----------

#[test]
fn stop_e_alvo_no_mesmo_candle_vence_o_stop_comprado() {
    // entrada em 100 (stop 97, alvo 106); o candle 2 toca 96 e 107
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "107", "96", "101"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    let o = unica(&r);
    assert_eq!(o.motivo, MotivoSaida::Stop);
    assert_eq!(o.saida, d("97"));
    assert_eq!(o.saida_em, hora(2));
}

#[test]
fn stop_e_alvo_no_mesmo_candle_vence_o_stop_vendido() {
    // vendido em 100 (stop 103, alvo 94); o candle 2 toca 104 e 93
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "104", "93", "99"),
    ];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    let o = unica(&r);
    assert_eq!((o.lado, o.motivo), (Lado::Vendido, MotivoSaida::Stop));
    assert_eq!(o.saida, d("103"));
}

#[test]
fn stop_e_alvo_no_proprio_candle_de_entrada_vence_o_stop() {
    let c = [parado(0, "100"), k(1, "100", "110", "90", "100")];
    let r = rodar_sim(&c, &[COMPRA, NADA], &sem_custos(Mercado::Spot));
    let o = unica(&r);
    assert_eq!(
        (o.motivo, o.saida, o.entrada_em),
        (MotivoSaida::Stop, d("97"), hora(1))
    );
}

#[test]
fn alvo_no_gap_executa_na_abertura_comprado() {
    // alvo 106, mas o candle 2 já abre em 108: max(abertura, alvo) = 108
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "108", "110", "107.5", "109"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    let o = unica(&r);
    assert_eq!((o.motivo, o.saida), (MotivoSaida::Alvo, d("108")));
}

#[test]
fn alvo_no_gap_executa_na_abertura_vendido() {
    // vendido em 100, alvo 94; o candle 2 abre em 92: min(abertura, alvo) = 92
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "92", "92.5", "90", "91"),
    ];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    let o = unica(&r);
    assert_eq!((o.motivo, o.saida), (MotivoSaida::Alvo, d("92")));
}

#[test]
fn alvo_sem_gap_executa_no_nivel() {
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "101", "107", "100.5", "105"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Alvo, d("106"))
    );
}

#[test]
fn stop_no_gap_executa_na_abertura() {
    // comprado: stop 97, abre em 95 → 95; vendido: stop 103, abre em 105 → 105
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "95", "96", "94", "95.5"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Stop, d("95"))
    );

    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "105", "106", "104", "105.5"),
    ];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Stop, d("105"))
    );
}

#[test]
fn stop_exatamente_no_nivel_conta() {
    // mínima == stop: `<=`, como no Python
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "100", "97", "98"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Stop, d("97"))
    );
}

// ---------- execução e mercado ----------

#[test]
fn sinal_executa_na_abertura_do_candle_seguinte() {
    // sinal no candle 0 (fecha em 100); o candle 1 abre em 101 → entrada em 101
    let c = [
        parado(0, "100"),
        k(1, "101", "102", "100.5", "101.5"),
        k(2, "101.5", "102", "101", "102"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    let o = unica(&r);
    assert_eq!((o.entrada_em, o.entrada), (hora(1), d("101")));
    // ninguém fecha: sai no fim do teste, no fechamento do último candle
    assert_eq!(
        (o.motivo, o.saida_em, o.saida),
        (MotivoSaida::FimDoTeste, hora(2), d("102"))
    );
}

#[test]
fn sinal_no_ultimo_candle_nao_executa() {
    let c = [parado(0, "100"), parado(1, "100")];
    let r = rodar_sim(&c, &[NADA, COMPRA], &sem_custos(Mercado::Spot));
    assert!(r.operacoes.is_empty());
}

#[test]
fn spot_nao_vende_a_descoberto() {
    let c = [parado(0, "100"), parado(1, "100"), parado(2, "100")];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Spot));
    assert!(r.operacoes.is_empty());
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    assert_eq!(unica(&r).lado, Lado::Vendido);
}

#[test]
fn spot_sai_no_cruzamento_e_nao_abre_vendido() {
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "102", "102.5", "101.5", "102"),
        parado(3, "102"),
    ];
    let r = rodar_sim(&c, &[COMPRA, VENDA, NADA, NADA], &sem_custos(Mercado::Spot));
    let o = unica(&r);
    assert_eq!(
        (o.motivo, o.saida_em, o.saida),
        (MotivoSaida::Cruzamento, hora(2), d("102"))
    );
}

#[test]
fn futuros_viram_a_mao_no_cruzamento() {
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "102", "102.5", "101.5", "102"),
        parado(3, "102"),
    ];
    let r = rodar_sim(
        &c,
        &[COMPRA, VENDA, NADA, NADA],
        &sem_custos(Mercado::Futuros),
    );
    assert_eq!(r.operacoes.len(), 2);
    let (a, b) = (&r.operacoes[0], &r.operacoes[1]);
    assert_eq!(
        (a.lado, a.motivo, a.saida_em),
        (Lado::Comprado, MotivoSaida::Cruzamento, hora(2))
    );
    // o vendido abre no mesmo candle e preço em que o comprado saiu
    assert_eq!(
        (b.lado, b.entrada_em, b.entrada),
        (Lado::Vendido, hora(2), d("102"))
    );
    assert_eq!(b.motivo, MotivoSaida::FimDoTeste);
}

#[test]
fn filtro_bloqueia_entrada_mas_nao_a_saida() {
    let bloqueia = |s: SaidaSinal| SaidaSinal {
        permite_long: false,
        permite_short: false,
        ..s
    };
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "102", "102.5", "101.5", "102"),
        parado(3, "102"),
    ];
    // compra bloqueada: nada abre
    let r = rodar_sim(
        &c,
        &[bloqueia(COMPRA), NADA, NADA, NADA],
        &sem_custos(Mercado::Spot),
    );
    assert!(r.operacoes.is_empty());
    // compra permitida, venda com filtro contrário: fecha no cruzamento e não abre vendido
    let r = rodar_sim(
        &c,
        &[COMPRA, bloqueia(VENDA), NADA, NADA],
        &sem_custos(Mercado::Futuros),
    );
    assert_eq!(unica(&r).motivo, MotivoSaida::Cruzamento);
}

#[test]
fn sem_take_profit_nao_sai_no_alvo() {
    let mut p = sem_custos(Mercado::Spot);
    p.risco.take_profit_pct = None;
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "150", "99", "140"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &p);
    assert_eq!(unica(&r).motivo, MotivoSaida::FimDoTeste);
}

// ---------- custos, tamanho e métricas ----------

#[test]
fn taxas_e_slippage_na_entrada_e_na_saida() {
    // spot, taxa 0,10 %, slippage 0,05 %, capital 1000, risco 1 %, stop 3 %, teto 25 % = 250.
    // entrada 100 → 100,05; qtd 250/100,05; saída no fim em 110 → 109,945.
    // Valores conferidos com decimal.Decimal (40 dígitos) no Python.
    let mut p = sem_custos(Mercado::Spot);
    p.taxa_pct = d("0.10");
    p.slippage_pct = d("0.05");
    p.risco.take_profit_pct = None;
    let c = [
        parado(0, "100"),
        k(1, "100", "101", "99.5", "100.5"),
        k(2, "100.5", "110", "100.4", "110"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &p);
    let o = unica(&r);
    let perto = |a: Decimal, b: &str| (a - d(b)).abs() < d("0.000000000001");
    assert_eq!((o.entrada, o.saida), (d("100.05"), d("109.945")));
    assert!(perto(o.qtd, "2.498750624687656171914042978"));
    assert!(
        perto(o.resultado, "24.20041229385307346326836582"),
        "{}",
        o.resultado
    );
    assert!(perto(r.taxas_pagas, "0.5247251374312843578210894553"));
    assert!(perto(r.capital_final, "1024.20041229385307346326836582"));
}

#[test]
fn vendido_com_slippage_entra_mais_baixo_e_sai_mais_alto() {
    let mut p = sem_custos(Mercado::Futuros);
    p.slippage_pct = d("0.05");
    let c = [parado(0, "100"), parado(1, "100"), parado(2, "100")];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &p);
    let o = unica(&r);
    assert_eq!((o.entrada, o.saida), (d("99.95"), d("100.05")));
    assert!(o.resultado < Decimal::ZERO);
}

#[test]
fn alavancagem_aumenta_o_teto_em_futuros() {
    let mut p = sem_custos(Mercado::Futuros);
    p.risco.stop_loss_pct = d("1"); // risco pede 1000 de nocional
    let c = [parado(0, "100"), parado(1, "100"), parado(2, "100")];
    assert_eq!(
        unica(&rodar_sim(&c, &[COMPRA, NADA, NADA], &p)).qtd,
        d("2.5")
    );
    p.alavancagem = d("2");
    assert_eq!(unica(&rodar_sim(&c, &[COMPRA, NADA, NADA], &p)).qtd, d("5"));
}

#[test]
fn curva_e_metricas() {
    // ganho de +10 % em 25 % do capital (+25), depois perda no stop (−3 % de 256,25 = −7,6875)
    let mut p = sem_custos(Mercado::Spot);
    p.risco.take_profit_pct = None;
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "110", "110", "110", "110"),
        parado(3, "100"),
        k(4, "100", "100", "96", "96"),
    ];
    let r = rodar_sim(&c, &[COMPRA, VENDA, COMPRA, NADA, NADA], &p);
    assert_eq!(r.operacoes.len(), 2);
    assert_eq!(r.operacoes[0].resultado, d("25"));
    assert_eq!(r.operacoes[1].motivo, MotivoSaida::Stop);
    assert_eq!(r.operacoes[1].resultado, d("-7.6875"));
    assert_eq!(r.capital_final, d("1017.3125"));
    // marcação a mercado a partir do 2º candle
    let curva: Vec<_> = r.curva.iter().map(|x| x.1).collect();
    assert_eq!(curva, vec![d("1000"), d("1025"), d("1025"), d("1017.3125")]);
    assert_eq!(r.curva[0].0, hora(1));
    let s = r.resumo();
    assert_eq!(s.operacoes, 2);
    assert_eq!(s.acerto_pct, d("50"));
    assert_eq!(s.fator_lucro, Some(d("25") / d("7.6875")));
    assert_eq!(s.retorno_pct, d("1.73125"));
    assert_eq!(s.buy_hold_pct, d("-4"));
    assert_eq!(
        s.drawdown_max_pct,
        (d("1017.3125") / d("1025") - Decimal::ONE) * d("100")
    );
    let a = s.arredondado();
    assert_eq!(
        (
            a.retorno_pct,
            a.acerto_pct,
            a.fator_lucro,
            a.drawdown_max_pct
        ),
        (d("1.73"), d("50"), Some(d("3.25")), d("-0.75"))
    );
}

#[test]
fn sem_perdas_nao_ha_fator_de_lucro() {
    let mut p = sem_custos(Mercado::Spot);
    p.risco.take_profit_pct = None;
    let c = [parado(0, "100"), parado(1, "100"), parado(2, "110")];
    let s = rodar_sim(&c, &[COMPRA, NADA, NADA], &p).resumo();
    assert_eq!((s.operacoes, s.fator_lucro), (1, None));
    assert_eq!(s.acerto_pct, d("100"));
}

#[test]
fn operacao_zerada_conta_como_perda() {
    // Python: perdas = resultado <= 0; com soma zero não há fator de lucro
    let c = [parado(0, "100"), parado(1, "100"), parado(2, "100")];
    let s = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot)).resumo();
    assert_eq!(
        (s.operacoes, s.acerto_pct, s.fator_lucro),
        (1, d("0"), None)
    );
}

#[test]
fn series_curtas_e_invalidas() {
    let p = sem_custos(Mercado::Spot);
    let r = rodar_sim(&[], &[], &p);
    assert_eq!(
        (r.operacoes.len(), r.curva.len(), r.buy_hold_pct),
        (0, 0, Decimal::ZERO)
    );
    assert_eq!(r.resumo().drawdown_max_pct, Decimal::ZERO);
    let r = rodar_sim(&[parado(0, "100")], &[COMPRA], &p);
    assert!(r.operacoes.is_empty());
    assert_eq!(r.capital_final, d("1000"));
    assert_eq!(
        simular(&[parado(0, "1")], &[], &p, "X"),
        Err(ErroBacktest::TamanhosDiferentes {
            candles: 1,
            sinais: 0
        })
    );
    assert_eq!(
        simular(&[parado(1, "1"), parado(0, "1")], &[NADA, NADA], &p, "X"),
        Err(ErroBacktest::ForaDeOrdem { indice: 1 })
    );
    assert_eq!(
        simular(&[parado(0, "1"), parado(0, "1")], &[NADA, NADA], &p, "X"),
        Err(ErroBacktest::ForaDeOrdem { indice: 1 })
    );
}

#[test]
fn parametros_do_config() {
    let mut cfg = Config::default();
    let p = Parametros::de_config(&cfg);
    assert_eq!((p.alavancagem, p.taxa_pct), (Decimal::ONE, d("0.10")));
    cfg.mercado = Mercado::Futuros;
    let p = Parametros::de_config(&cfg);
    assert_eq!(
        (p.alavancagem, p.taxa_pct, p.slippage_pct),
        (d("2"), d("0.05"), d("0.05"))
    );
    assert_eq!(p.capital_inicial, d("1000"));
}

#[test]
fn rodar_usa_a_estrategia() {
    use autotrade_estrategia::EmaCross;
    // estratégia recusa candle aberto; o erro sobe como ErroBacktest::Estrategia
    let aberto = Candle::novo(
        hora(0),
        hora(1),
        d("1"),
        d("1"),
        d("1"),
        d("1"),
        d("1"),
        false,
    )
    .unwrap();
    let e = EmaCross::nova(9, 21, None).unwrap();
    assert!(matches!(
        rodar(&[aberto], &e, &sem_custos(Mercado::Spot), "X"),
        Err(ErroBacktest::Estrategia(_))
    ));
}

// ---------- ajuste da revisão R3.D1: níveis exatos e último ponto da curva ----------

#[test]
fn stop_exatamente_no_nivel_conta_vendido() {
    // vendido em 100, stop 103; máxima == 103 (`>=`, como no Python)
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "103", "99", "101"),
    ];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Stop, d("103"))
    );
}

#[test]
fn alvo_exatamente_no_nivel_conta_comprado() {
    // comprado em 100, alvo 106; máxima == 106
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "106", "99", "105"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &sem_custos(Mercado::Spot));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Alvo, d("106"))
    );
}

#[test]
fn alvo_exatamente_no_nivel_conta_vendido() {
    // vendido em 100, alvo 94; mínima == 94
    let c = [
        parado(0, "100"),
        parado(1, "100"),
        k(2, "100", "101", "94", "95"),
    ];
    let r = rodar_sim(&c, &[VENDA, NADA, NADA], &sem_custos(Mercado::Futuros));
    assert_eq!(
        (unica(&r).motivo, unica(&r).saida),
        (MotivoSaida::Alvo, d("94"))
    );
}

#[test]
fn fim_do_teste_atualiza_o_ultimo_ponto_da_curva() {
    // Com taxa e slippage, sair no fim custa mais que a marcação a mercado. O último ponto é o
    // pior da curva, então o drawdown muda se ele não for trocado pelo capital final.
    let mut p = sem_custos(Mercado::Spot);
    p.taxa_pct = d("0.10");
    p.slippage_pct = d("0.05");
    p.risco.take_profit_pct = None;
    let c = [
        parado(0, "100"),
        k(1, "100", "105", "99.5", "105"),
        k(2, "105", "105", "100", "100"),
    ];
    let r = rodar_sim(&c, &[COMPRA, NADA, NADA], &p);
    let o = unica(&r);
    assert_eq!(o.motivo, MotivoSaida::FimDoTeste);
    let (pico, ultimo) = (r.curva[0].1, r.curva[1].1);
    assert_eq!(ultimo, r.capital_final, "último ponto = capital final");
    // marcação sem a saída seria capital antes da saída + qtd * (100 − entrada); o final é menor
    let marcado =
        p.capital_inicial - o.qtd * o.entrada * d("0.001") + o.qtd * (d("100") - o.entrada);
    assert!(r.capital_final < marcado);
    assert_eq!(
        r.resumo().drawdown_max_pct,
        (r.capital_final / pico - Decimal::ONE) * d("100")
    );
}
