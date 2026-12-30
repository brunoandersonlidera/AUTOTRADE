//! R5.D3: concorrência real no banco e queda entre reserva e envio.
//!
//! As duas threads abrem conexões próprias no mesmo arquivo SQLite (WAL), como dois processos.
//! A decisão de risco é a `avaliar` da R5.D1, chamada dentro da transação da entrada
//! (`Banco::inserir_entrada_avaliada`, R5.D2).

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use autotrade_armazenamento::{Banco, ComandoOperador, ExposicaoReservada, NovaReserva};
use autotrade_dominio::{
    Ambiente, DateTime, Decimal, EstadoOrdem, Intencao, Lado, LadoOrdem, Mercado, NovaIntencao,
    Simbolo, TipoOrdem, Utc,
};
use autotrade_exchange::{ExchangeFalsa, Metodo};
use autotrade_motor::{
    Decisao, Finalidade, ParametrosReconciliacao, PedidoEmissao, ResultadoEmissao, client_order_id,
    decision_id, emitir, reconciliar,
};
use autotrade_risco::{
    DiaRisco, Efeito, LimitesVenue, PedidoRisco, PoliticaRisco, Recusa, SituacaoVenue, avaliar,
};
use chrono::TimeZone;

/// Pasta temporária própria do teste, apagada no fim.
struct Pasta(PathBuf);

impl Pasta {
    fn nova() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "autotrade-reserva-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Pasta(p)
    }
    fn banco(&self) -> PathBuf {
        self.0.join("autotrade.db")
    }
}

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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

fn decisao(hora: u32) -> Decisao {
    Decisao {
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        candle_em: Utc.with_ymd_and_hms(2026, 12, 30, hora, 0, 0).unwrap(),
        lado: LadoOrdem::Compra,
        finalidade: Finalidade::Entrada,
    }
}

fn reserva(valor: &str) -> NovaReserva {
    NovaReserva {
        ativo: "USDT".into(),
        valor: d(valor),
    }
}

/// A intenção que o emissor grava para esta decisão (mesmos ids derivados).
fn intencao(dec: &Decisao, qtd: &str) -> Intencao {
    let did = decision_id(dec).unwrap();
    Intencao::nova(NovaIntencao {
        client_order_id: client_order_id(&did).unwrap(),
        decision_id: did,
        ambiente: dec.ambiente,
        conta: dec.conta.clone(),
        mercado: dec.mercado,
        simbolo: dec.simbolo.clone(),
        lado: dec.lado,
        tipo: TipoOrdem::Mercado,
        qtd: d(qtd),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        criada_em: t(0),
    })
    .unwrap()
}

fn pedido_emissao(dec: Decisao, qtd: &str, valor: &str) -> PedidoEmissao {
    PedidoEmissao {
        decisao: dec,
        tipo: TipoOrdem::Mercado,
        qtd: d(qtd),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        reserva: Some(reserva(valor)),
    }
}

fn politica(orcamento: &str) -> PoliticaRisco {
    let limites = LimitesVenue::novo(5, d("5"))
        .unwrap()
        .com_orcamento("USDT", d(orcamento))
        .unwrap();
    PoliticaRisco::nova(1).com_venue("binance", limites)
}

/// A `SituacaoVenue` montada com o que o banco leu na transação.
fn situacao(e: &ExposicaoReservada) -> SituacaoVenue {
    SituacaoVenue {
        posicoes_abertas: 0,
        entradas_pendentes: e.reservas_ativas,
        capital: d("1000"),
        dia: DiaRisco::atualizar(None, t(0), d("1000")),
        reservado: BTreeMap::from([("USDT".to_owned(), e.reservado)]),
    }
}

fn pedido_risco(valor: &str) -> PedidoRisco<'static> {
    PedidoRisco {
        venue: "binance",
        mercado: Mercado::Spot,
        lado: Lado::Comprado,
        efeito: Efeito::Aumenta,
        reserva: Some(("USDT", d(valor))),
        agora: t(0),
    }
}

/// Entrada avaliada pela política dentro da transação.
fn entrada_avaliada(
    b: &mut Banco,
    dec: &Decisao,
    valor: &str,
    orcamento: &str,
) -> Result<(), Recusa> {
    let p = politica(orcamento);
    b.inserir_entrada_avaliada("binance", &intencao(dec, "0.01"), &reserva(valor), |e| {
        avaliar(&p, &situacao(e), &pedido_risco(valor)).map(|_| ())
    })
    .unwrap()
}

fn exposicao(b: &Banco) -> ExposicaoReservada {
    b.exposicao_reservada("binance", Ambiente::Demo, "principal", "USDT")
        .unwrap()
}

fn falsa() -> ExchangeFalsa {
    let f = ExchangeFalsa::nova();
    f.definir_preco(&btc(), d("50000"))
        .definir_conta("binance", "principal");
    f
}

fn params() -> ParametrosReconciliacao {
    ParametrosReconciliacao {
        consultas_inconclusivas: 3,
        intervalo_entre_consultas: Duration::from_secs(30),
        espera_em_envio: Duration::from_secs(10),
    }
}

// --- concorrência ----------------------------------------------------------------------------

#[test]
fn duas_threads_de_60_com_orcamento_100_reservam_uma_so() {
    for rodada in 0..20 {
        let p = Pasta::nova();
        Banco::abrir(&p.banco()).unwrap(); // cria e migra antes das threads
        let largada = Arc::new(Barrier::new(2));
        // Quantas decisões de risco rodam ao mesmo tempo (deve ser no máximo 1).
        let dentro = Arc::new(AtomicU32::new(0));
        let maximo = Arc::new(AtomicU32::new(0));
        let threads: Vec<_> = [10, 11]
            .into_iter()
            .map(|hora| {
                let (caminho, largada) = (p.banco(), Arc::clone(&largada));
                let (dentro, maximo) = (Arc::clone(&dentro), Arc::clone(&maximo));
                thread::spawn(move || {
                    let mut b = Banco::abrir(&caminho).unwrap();
                    let pol = politica("100");
                    let dec = decisao(hora);
                    largada.wait();
                    b.inserir_entrada_avaliada(
                        "binance",
                        &intencao(&dec, "0.01"),
                        &reserva("60"),
                        |e| {
                            let agora = dentro.fetch_add(1, Ordering::SeqCst) + 1;
                            maximo.fetch_max(agora, Ordering::SeqCst);
                            // Alarga a janela: se a trava não segurasse, a outra entraria aqui.
                            thread::sleep(Duration::from_millis(20));
                            let r = avaliar(&pol, &situacao(e), &pedido_risco("60")).map(|_| ());
                            dentro.fetch_sub(1, Ordering::SeqCst);
                            r
                        },
                    )
                    .unwrap()
                })
            })
            .collect();
        let resultados: Vec<Result<(), Recusa>> =
            threads.into_iter().map(|h| h.join().unwrap()).collect();

        let aceitas = resultados.iter().filter(|r| r.is_ok()).count();
        assert_eq!(aceitas, 1, "rodada {rodada}: {resultados:?}");
        assert!(
            resultados.iter().any(|r| matches!(
                r,
                Err(Recusa::OrcamentoInsuficiente { reservado, pedido, .. })
                    if *reservado == d("60") && *pedido == d("60")
            )),
            "rodada {rodada}: a recusada viu a reserva da outra: {resultados:?}"
        );
        assert_eq!(maximo.load(Ordering::SeqCst), 1, "rodada {rodada}");
        let b = Banco::abrir(&p.banco()).unwrap();
        assert_eq!(
            exposicao(&b),
            ExposicaoReservada {
                reservado: d("60"),
                reservas_ativas: 1
            },
            "rodada {rodada}"
        );
        assert_eq!(
            b.intencoes_nos_estados(&[EstadoOrdem::Preparada])
                .unwrap()
                .len(),
            1,
            "rodada {rodada}: a recusada não deixou intenção"
        );
    }
}

/// Controle: sem a leitura dentro da transação, a mesma corrida reserva 120. Mostra que o teste
/// acima cria a corrida de verdade (as duas leem antes de qualquer uma gravar).
#[test]
fn controle_lendo_fora_da_transacao_as_duas_reservam() {
    let p = Pasta::nova();
    Banco::abrir(&p.banco()).unwrap();
    let leram = Arc::new(Barrier::new(2));
    let threads: Vec<_> = [10, 11]
        .into_iter()
        .map(|hora| {
            let (caminho, leram) = (p.banco(), Arc::clone(&leram));
            thread::spawn(move || {
                let mut b = Banco::abrir(&caminho).unwrap();
                let e = exposicao(&b);
                leram.wait();
                let r = avaliar(&politica("100"), &situacao(&e), &pedido_risco("60"));
                if r.is_ok() {
                    b.inserir_entrada(
                        "binance",
                        &intencao(&decisao(hora), "0.01"),
                        Some(&reserva("60")),
                    )
                    .unwrap();
                }
                r.is_ok()
            })
        })
        .collect();
    let aceitas = threads
        .into_iter()
        .map(|h| h.join().unwrap())
        .filter(|ok| *ok)
        .count();
    assert_eq!(aceitas, 2);
    assert_eq!(
        exposicao(&Banco::abrir(&p.banco()).unwrap()).reservado,
        d("120"),
        "é isto que a transação impede"
    );
}

// --- queda entre reserva e envio -------------------------------------------------------------

#[test]
fn queda_antes_do_envio_preserva_a_reserva_e_a_retomada_envia_uma_vez() {
    let p = Pasta::nova();
    let f = falsa();
    let dec = decisao(10);
    let did = decision_id(&dec).unwrap();
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        assert_eq!(entrada_avaliada(&mut b, &dec, "500", "600"), Ok(()));
        // o processo cai aqui: intenção PREPARADA e reserva ATIVA, nada foi à rede
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.reserva(&did).unwrap().unwrap().estado, "ATIVA");
    assert_eq!(exposicao(&b).reservado, d("500"));
    // A reconciliação não mexe em PREPARADA, e a reserva continua contando no orçamento.
    assert!(
        reconciliar(&mut b, &f, "binance", &params(), t(60))
            .unwrap()
            .itens
            .is_empty()
    );
    assert_eq!(b.reserva(&did).unwrap().unwrap().estado, "ATIVA");
    assert!(matches!(
        entrada_avaliada(&mut b, &decisao(11), "200", "600"),
        Err(Recusa::OrcamentoInsuficiente { .. })
    ));
    // O laço recalcula a mesma decisão: retoma, envia uma vez e converte a reserva.
    let r = emitir(
        &mut b,
        &f,
        "binance",
        &pedido_emissao(dec.clone(), "0.01", "500"),
        t(61),
    )
    .unwrap();
    assert!(
        matches!(
            r,
            ResultadoEmissao::Aceita {
                estado: EstadoOrdem::Preenchida,
                ..
            }
        ),
        "{r:?}"
    );
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!(
        (res.convertido, res.estado.as_str()),
        (d("500"), "CONVERTIDA")
    );
    // P7: a posição aberta segue comprometendo os 500
    assert_eq!(exposicao(&b).reservado, d("500"));
    // de novo: nada mais é enviado
    emitir(
        &mut b,
        &f,
        "binance",
        &pedido_emissao(dec, "0.01", "500"),
        t(62),
    )
    .unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn queda_em_envio_sem_ordem_preserva_a_reserva_ate_o_operador() {
    let p = Pasta::nova();
    let f = falsa();
    let dec = decisao(10);
    let did = decision_id(&dec).unwrap();
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        entrada_avaliada(&mut b, &dec, "500", "600").unwrap();
        b.iniciar_envio(&did, t(1)).unwrap();
        // o processo cai antes da chamada à corretora: EM_ENVIO e nenhuma ordem lá
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    let mut estados = Vec::new();
    for ciclo in 1..=5 {
        let rel = reconciliar(&mut b, &f, "binance", &params(), t(ciclo * 60)).unwrap();
        estados.extend(rel.itens.iter().map(|i| i.depois));
        // sem prova do desfecho, a reserva não é liberada nem convertida
        let res = b.reserva(&did).unwrap().unwrap();
        assert_eq!(res.estado, "ATIVA", "ciclo {ciclo}");
        assert_eq!(exposicao(&b).reservado, d("500"), "ciclo {ciclo}");
    }
    assert_eq!(
        estados.last(),
        Some(&EstadoOrdem::EmConciliacao),
        "{estados:?}"
    );
    b.rejeitar_por_operador(
        &did,
        &ComandoOperador {
            autor: "dono".into(),
            motivo: "conferido no painel: a ordem não existe".into(),
        },
        t(400),
    )
    .unwrap();
    let res = b.reserva(&did).unwrap().unwrap();
    assert_eq!((res.liberado, res.estado.as_str()), (d("500"), "LIBERADA"));
    assert_eq!(exposicao(&b).reservado, Decimal::ZERO);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

// --- R5.D4: orçamento conta posição aberta; base do dia gravada ------------------------------

#[test]
fn orcamento_conta_a_posicao_ate_a_saida_de_ponta_a_ponta() {
    // SPEC-002 P7: com orçamento 100, a entrada de 60 preenchida não abre espaço para outra.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let entrada = pedido_emissao(decisao(10), "0.01", "60");
    assert!(matches!(
        emitir(&mut b, &f, "binance", &entrada, t(0)).unwrap(),
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    assert_eq!(exposicao(&b).reservado, d("60"));
    assert!(matches!(
        entrada_avaliada(&mut b, &decisao(11), "60", "100"),
        Err(Recusa::OrcamentoInsuficiente { reservado, .. }) if reservado == d("60")
    ));
    // a saída do robô, preenchida, devolve o convertido
    let mut dec = decisao(12);
    dec.lado = LadoOrdem::Venda;
    dec.finalidade = Finalidade::Saida;
    let saida = PedidoEmissao {
        reserva: None,
        ..pedido_emissao(dec, "0.01", "1")
    };
    assert!(matches!(
        emitir(&mut b, &f, "binance", &saida, t(10)).unwrap(),
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    assert_eq!(exposicao(&b).reservado, Decimal::ZERO);
    assert_eq!(entrada_avaliada(&mut b, &decisao(11), "60", "100"), Ok(()));
}

#[test]
fn perda_de_6_pct_continua_bloqueada_depois_do_reinicio_e_a_virada_libera() {
    // SPEC-002 P8. Base 1000 no dia; capital cai para 940 (−6 %, limite 5 %).
    let p = Pasta::nova();
    let pol = politica("1000");
    let tentar = |b: &mut Banco, quando: DateTime<Utc>, capital: &str| {
        let base = b
            .base_do_dia("binance", Ambiente::Demo, "principal", quando, d(capital))
            .unwrap();
        let sit = SituacaoVenue {
            capital: d(capital),
            dia: DiaRisco {
                dia: base.dia,
                capital_inicio: base.capital_inicio,
            },
            ..situacao(&exposicao(b))
        };
        let mut pedido = pedido_risco("10");
        pedido.agora = quando;
        avaliar(&pol, &sit, &pedido)
    };
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        assert!(
            tentar(&mut b, t(0), "1000").is_ok(),
            "primeiro ciclo grava a base"
        );
        assert!(matches!(
            tentar(&mut b, t(60), "940"),
            Err(Recusa::PerdaDiaria { inicio, .. }) if inicio == d("1000")
        ));
    }
    // reinício no mesmo dia: a base não vira 940
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert!(matches!(
        tentar(&mut b, t(120), "940"),
        Err(Recusa::PerdaDiaria { inicio, .. }) if inicio == d("1000")
    ));
    // virada do dia UTC (31/12 00:00): nova base 940, entrada liberada
    let amanha = Utc.with_ymd_and_hms(2026, 12, 31, 0, 0, 0).unwrap();
    assert_eq!(tentar(&mut b, amanha, "940").map(|_| ()), Ok(()));
}
