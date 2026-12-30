use super::*;
use std::str::FromStr;

use chrono::TimeZone;
use proptest::prelude::*;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn em(dia: u32, h: u32, m: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, dia, h, m, s).unwrap()
}

fn data(dia: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, dia).unwrap()
}

fn politica() -> PoliticaRisco {
    let binance = LimitesVenue::da_config(&ConfigRisco::default())
        .unwrap()
        .com_orcamento("USDT", d("100"))
        .unwrap();
    PoliticaRisco::nova(7).com_venue("binance", binance)
}

fn situacao() -> SituacaoVenue {
    SituacaoVenue {
        posicoes_abertas: 0,
        entradas_pendentes: 0,
        capital: d("1000"),
        dia: DiaRisco {
            dia: data(30),
            capital_inicio: d("1000"),
        },
        reservado: BTreeMap::new(),
    }
}

fn entrada(valor: &str) -> PedidoRisco<'static> {
    PedidoRisco {
        venue: "binance",
        mercado: Mercado::Spot,
        lado: Lado::Comprado,
        efeito: Efeito::Aumenta,
        reserva: Some(("USDT", d(valor))),
        agora: em(30, 12, 0, 0),
    }
}

fn saida() -> PedidoRisco<'static> {
    PedidoRisco {
        efeito: Efeito::Reduz,
        reserva: None,
        ..entrada("1")
    }
}

const OK: Result<Aprovacao, Recusa> = Ok(Aprovacao { versao_politica: 7 });

#[test]
fn entrada_dentro_dos_limites_traz_a_versao_da_politica() {
    assert_eq!(avaliar(&politica(), &situacao(), &entrada("60")), OK);
}

#[test]
fn duas_de_60_com_orcamento_100_nao_reservam_120() {
    let p = politica();
    let mut s = situacao();
    assert_eq!(avaliar(&p, &s, &entrada("60")), OK);
    // quem chama grava a reserva (R5.D2) e a próxima avaliação a enxerga
    s.reservado.insert("USDT".into(), d("60"));
    s.entradas_pendentes = 1;
    assert_eq!(
        avaliar(&p, &s, &entrada("60")),
        Err(Recusa::OrcamentoInsuficiente {
            ativo: "USDT".into(),
            orcamento: d("100"),
            reservado: d("60"),
            pedido: d("60"),
        })
    );
    // exatamente o que falta cabe
    assert_eq!(avaliar(&p, &s, &entrada("40")), OK);
    assert!(avaliar(&p, &s, &entrada("40.00000001")).is_err());
}

#[test]
fn orcamento_por_ativo_e_ativo_sem_orcamento_e_recusado() {
    let p = politica();
    let mut s = situacao();
    s.reservado.insert("BTC".into(), d("1000000"));
    // reserva de outro ativo não consome o de USDT
    assert_eq!(avaliar(&p, &s, &entrada("100")), OK);
    let mut pedido = entrada("1");
    pedido.reserva = Some(("BTC", d("0.01")));
    assert_eq!(
        avaliar(&p, &s, &pedido),
        Err(Recusa::SemOrcamento("BTC".into()))
    );
}

#[test]
fn estouro_do_decimal_e_nao_cabe_e_nao_panico() {
    let limites = LimitesVenue::novo(5, d("5"))
        .unwrap()
        .com_orcamento("USDT", Decimal::MAX)
        .unwrap();
    let p = PoliticaRisco::nova(7).com_venue("binance", limites);
    let mut s = situacao();
    s.reservado.insert("USDT".into(), Decimal::MAX);
    let mut pedido = entrada("1");
    pedido.reserva = Some(("USDT", Decimal::MAX));
    assert!(matches!(
        avaliar(&p, &s, &pedido),
        Err(Recusa::OrcamentoInsuficiente { .. })
    ));
}

#[test]
fn venue_sem_politica_bloqueia_entrada_mas_nao_saida() {
    let mut pedido = entrada("10");
    pedido.venue = "outra";
    assert_eq!(
        avaliar(&politica(), &situacao(), &pedido),
        Err(Recusa::SemPolitica("outra".into()))
    );
    let mut s = saida();
    s.venue = "outra";
    assert_eq!(avaliar(&politica(), &situacao(), &s), OK);
}

#[test]
fn limites_sao_da_venue_do_pedido() {
    // A venue "carteira" tem limite de 1 posição e orçamento 10; a binance, o padrão.
    let carteira = LimitesVenue::novo(1, d("2"))
        .unwrap()
        .com_orcamento("USDT", d("10"))
        .unwrap();
    let p = politica().com_venue("carteira", carteira);
    let mut s = situacao();
    s.posicoes_abertas = 1;
    s.reservado.insert("USDT".into(), d("5"));
    let mut na_carteira = entrada("1");
    na_carteira.venue = "carteira";
    assert_eq!(
        avaliar(&p, &s, &na_carteira),
        Err(Recusa::MaxPosicoes {
            ocupadas: 1,
            limite: 1
        })
    );
    assert_eq!(avaliar(&p, &s, &entrada("60")), OK);
}

#[test]
fn entrada_sem_reserva_ou_com_reserva_invalida_e_recusada() {
    let mut pedido = entrada("1");
    pedido.reserva = None;
    assert_eq!(
        avaliar(&politica(), &situacao(), &pedido),
        Err(Recusa::SemReserva)
    );
    for (ativo, valor) in [("USDT", "0"), ("USDT", "-5"), ("", "10")] {
        pedido.reserva = Some((ativo, d(valor)));
        assert_eq!(
            avaliar(&politica(), &situacao(), &pedido),
            Err(Recusa::ReservaInvalida {
                ativo: ativo.into(),
                valor: d(valor)
            })
        );
    }
}

#[test]
fn spot_nao_abre_vendido_e_futuros_abre() {
    let mut pedido = entrada("10");
    pedido.lado = Lado::Vendido;
    assert_eq!(
        avaliar(&politica(), &situacao(), &pedido),
        Err(Recusa::VendidoNoSpot)
    );
    pedido.mercado = Mercado::Futuros;
    assert_eq!(avaliar(&politica(), &situacao(), &pedido), OK);
    // fechar um vendido (futuros) ou vender o comprado (spot) é redução e passa
    let mut s = saida();
    s.lado = Lado::Vendido;
    assert_eq!(avaliar(&politica(), &situacao(), &s), OK);
}

#[test]
fn maximo_de_posicoes_conta_as_entradas_pendentes() {
    let p = politica(); // padrão: 5
    let mut s = situacao();
    s.posicoes_abertas = 4;
    assert_eq!(avaliar(&p, &s, &entrada("10")), OK);
    // robo.py: len(posicoes) >= max bloqueia
    s.posicoes_abertas = 5;
    assert_eq!(
        avaliar(&p, &s, &entrada("10")),
        Err(Recusa::MaxPosicoes {
            ocupadas: 5,
            limite: 5
        })
    );
    // 3 abertas + 2 entradas incertas ou em envio já ocupam as 5 vagas
    s.posicoes_abertas = 3;
    s.entradas_pendentes = 2;
    assert_eq!(
        avaliar(&p, &s, &entrada("10")),
        Err(Recusa::MaxPosicoes {
            ocupadas: 5,
            limite: 5
        })
    );
    s.entradas_pendentes = u32::MAX; // sem estouro
    assert!(matches!(
        avaliar(&p, &s, &entrada("10")),
        Err(Recusa::MaxPosicoes { .. })
    ));
    assert_eq!(avaliar(&p, &s, &saida()), OK);
}

#[test]
fn perda_diaria_igual_a_referencia() {
    // robo.py: capital < capital_inicio_dia × (1 − 5/100) bloqueia. Limite: 950.
    let p = politica();
    let mut s = situacao();
    s.capital = d("950");
    assert_eq!(
        avaliar(&p, &s, &entrada("10")),
        OK,
        "no limite exato ainda passa"
    );
    s.capital = d("949.99999999");
    assert_eq!(
        avaliar(&p, &s, &entrada("10")),
        Err(Recusa::PerdaDiaria {
            capital: d("949.99999999"),
            inicio: d("1000"),
            limite_pct: d("5"),
        })
    );
    assert_eq!(avaliar(&p, &s, &saida()), OK, "saídas continuam");
    // capital subindo não bloqueia
    s.capital = d("1500");
    assert_eq!(avaliar(&p, &s, &entrada("10")), OK);
}

#[test]
fn dia_utc_grava_o_capital_no_primeiro_ciclo() {
    let primeiro = DiaRisco::atualizar(None, em(30, 0, 0, 0), d("1000"));
    assert_eq!(
        primeiro,
        DiaRisco {
            dia: data(30),
            capital_inicio: d("1000")
        }
    );
    // mesmo dia: mantém a base mesmo com o capital mudando
    let mesmo = DiaRisco::atualizar(Some(&primeiro), em(30, 23, 59, 59), d("900"));
    assert_eq!(mesmo, primeiro);
    assert!(mesmo.perda_atingida(d("900"), d("5")));
    // virou o dia UTC: nova base, e a perda de ontem não bloqueia mais
    let amanha = DiaRisco::atualizar(Some(&mesmo), em(31, 0, 0, 0), d("900"));
    assert_eq!(
        amanha,
        DiaRisco {
            dia: data(31),
            capital_inicio: d("900")
        }
    );
    assert!(!amanha.perda_atingida(d("900"), d("5")));
}

#[test]
fn dia_e_o_utc_e_nao_o_local() {
    // 30/12 23:30 em Cuiabá (UTC−4) já é 31/12 03:30 em UTC.
    let fuso = chrono::FixedOffset::west_opt(4 * 3600).unwrap();
    let local = fuso.with_ymd_and_hms(2026, 12, 30, 23, 30, 0).unwrap();
    let dia = DiaRisco::atualizar(None, local.with_timezone(&Utc), d("1000"));
    assert_eq!(dia.dia, data(31));
}

#[test]
fn relogio_voltando_nao_troca_a_base() {
    let hoje = DiaRisco {
        dia: data(30),
        capital_inicio: d("1000"),
    };
    // o relógio volta para o dia 29 com o capital em 900: trocar a base para 900 afrouxaria o
    // limite. Mantém a de 1000.
    let depois = DiaRisco::atualizar(Some(&hoje), em(29, 23, 0, 0), d("900"));
    assert_eq!(depois, hoje);
    // e, enquanto o relógio não chegar ao dia gravado, aumentos são recusados
    let mut s = situacao();
    s.dia = depois;
    let mut pedido = entrada("10");
    pedido.agora = em(29, 23, 0, 0);
    assert_eq!(
        avaliar(&politica(), &s, &pedido),
        Err(Recusa::DiaDesatualizado {
            gravado: data(30),
            hoje: data(29)
        })
    );
    assert_eq!(avaliar(&politica(), &s, &saida()), OK);
}

#[test]
fn dia_de_ontem_nao_vale_para_hoje() {
    let mut s = situacao();
    s.dia.dia = data(29);
    assert_eq!(
        avaliar(&politica(), &s, &entrada("10")),
        Err(Recusa::DiaDesatualizado {
            gravado: data(29),
            hoje: data(30)
        })
    );
}

#[test]
fn saida_passa_com_tudo_estourado() {
    let mut s = situacao();
    s.posicoes_abertas = 99;
    s.capital = d("1");
    s.dia.dia = data(1);
    s.reservado.insert("USDT".into(), d("1000"));
    assert_eq!(avaliar(&politica(), &s, &saida()), OK);
    assert_eq!(avaliar(&PoliticaRisco::nova(7), &s, &saida()), OK);
}

#[test]
fn limites_fora_da_faixa_sao_recusados() {
    assert_eq!(
        LimitesVenue::novo(0, d("5")),
        Err(ErroPolitica::MaxPosicoes)
    );
    for v in ["0", "-1", "100.01"] {
        assert_eq!(
            LimitesVenue::novo(5, d(v)),
            Err(ErroPolitica::PerdaDiaria(d(v)))
        );
    }
    assert!(LimitesVenue::novo(1, d("100")).is_ok());
    let l = LimitesVenue::novo(5, d("5")).unwrap();
    assert!(l.clone().com_orcamento("", d("1")).is_err());
    assert!(l.clone().com_orcamento("USDT", d("-1")).is_err());
    assert_eq!(
        l.com_orcamento("USDT", d("0")).unwrap().orcamento("USDT"),
        Some(d("0"))
    );
}

#[test]
fn da_config_usa_os_padroes_sem_aumentar() {
    let l = LimitesVenue::da_config(&ConfigRisco::default()).unwrap();
    assert_eq!(l.max_posicoes_abertas(), 5);
    assert_eq!(l.perda_diaria_max_pct(), d("5"));
    assert_eq!(
        l.orcamento("USDT"),
        None,
        "orçamento não vem da configuração"
    );
}

proptest! {
    /// Qualquer sequência de pedidos, aplicada em ordem como a R5.D2 fará, nunca soma reservas
    /// acima do orçamento, e só é recusada quando não cabe.
    #[test]
    fn reservas_aceitas_nunca_passam_do_orcamento(
        orcamento in 0u32..500,
        pedidos in proptest::collection::vec(1u32..200, 1..30),
    ) {
        let limites = LimitesVenue::novo(1000, d("5"))
            .unwrap()
            .com_orcamento("USDT", Decimal::from(orcamento))
            .unwrap();
        let p = PoliticaRisco::nova(7).com_venue("binance", limites);
        let mut s = situacao();
        let mut total = Decimal::ZERO;
        for v in pedidos {
            let v = Decimal::from(v);
            let mut pedido = entrada("1");
            pedido.reserva = Some(("USDT", v));
            match avaliar(&p, &s, &pedido) {
                Ok(_) => {
                    total += v;
                    s.reservado.insert("USDT".into(), total);
                }
                Err(Recusa::OrcamentoInsuficiente { .. }) => {
                    prop_assert!(total + v > Decimal::from(orcamento));
                }
                Err(outra) => prop_assert!(false, "recusa inesperada: {outra}"),
            }
            prop_assert!(total <= Decimal::from(orcamento));
        }
    }
}
