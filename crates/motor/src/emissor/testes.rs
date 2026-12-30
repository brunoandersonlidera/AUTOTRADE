use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use autotrade_armazenamento::TentativaEnvio;
use autotrade_exchange::{Comportamento, ExchangeFalsa, Metodo};
use chrono::TimeZone;

use super::*;

struct Pasta(PathBuf);

impl Pasta {
    fn nova() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "autotrade-emissor-{}-{}",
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

fn t(seg: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(1_767_000_000 + seg, 0).unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn decisao() -> Decisao {
    Decisao {
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        candle_em: Utc.with_ymd_and_hms(2026, 12, 29, 10, 0, 0).unwrap(),
        lado: LadoOrdem::Compra,
        finalidade: Finalidade::Entrada,
    }
}

fn pedido() -> PedidoEmissao {
    PedidoEmissao {
        decisao: decisao(),
        tipo: TipoOrdem::Mercado,
        qtd: d("0.01"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        reserva: Some(NovaReserva {
            ativo: "USDT".into(),
            valor: d("500"),
        }),
    }
}

fn falsa() -> ExchangeFalsa {
    let f = ExchangeFalsa::nova();
    f.definir_preco(&btc(), d("50000"))
        .definir_conta("binance", "principal");
    f
}

fn did() -> DecisionId {
    decision_id(&decisao()).unwrap()
}

fn estado(b: &Banco) -> EstadoOrdem {
    b.intencao(&did()).unwrap().unwrap().intencao.estado()
}

// --- derivação -------------------------------------------------------------------------------

#[test]
fn decision_id_tem_formato_fixo() {
    assert_eq!(
        did().como_str(),
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra|entrada"
    );
}

/// Valor fixo: se a derivação mudar sem trocar a versão, este teste falha. Um id diferente
/// depois de atualizar o programa faria a mesma decisão parecer nova.
#[test]
fn client_order_id_e_estavel() {
    let c = client_order_id(&did()).unwrap();
    assert_eq!(c.como_str(), GOLDEN_CLIENT_ID);
}

const GOLDEN_CLIENT_ID: &str = "lat1-3a44c78104791787759ee746e4e53b0";

#[test]
fn client_order_id_cabe_na_regra_da_binance() {
    let mut variacoes = vec![decisao()];
    let mut x = decisao();
    x.conta = "c".repeat(60);
    variacoes.push(x);
    for v in variacoes {
        let c = client_order_id(&decision_id(&v).unwrap()).unwrap();
        let s = c.como_str();
        assert_eq!(s.len(), 36, "{s}");
        assert!(s.starts_with("lat1-"));
        // ^[\.A-Z\:/a-z0-9_-]{1,36}$ (doc de futuros) e só minúsculas, dígitos e '-'.
        assert!(
            s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "{s}"
        );
    }
}

#[test]
fn cada_campo_da_decisao_muda_os_ids() {
    let base = decisao();
    let mut outras = Vec::new();
    let mut x = base.clone();
    x.ambiente = Ambiente::Producao;
    outras.push(x);
    let mut x = base.clone();
    x.conta = "outra".into();
    outras.push(x);
    let mut x = base.clone();
    x.mercado = Mercado::Futuros;
    outras.push(x);
    let mut x = base.clone();
    x.simbolo = Simbolo::novo("ETH", "USDT").unwrap();
    outras.push(x);
    let mut x = base.clone();
    x.candle_em = base.candle_em + chrono::Duration::milliseconds(1);
    outras.push(x);
    let mut x = base.clone();
    x.lado = LadoOrdem::Venda;
    outras.push(x);
    let mut x = base.clone();
    x.finalidade = Finalidade::Saida;
    outras.push(x);
    let mut x = base.clone();
    x.finalidade = Finalidade::Stop;
    outras.push(x);
    let mut x = base.clone();
    x.finalidade = Finalidade::StopCorretora;
    outras.push(x);

    let mut dids = vec![decision_id(&base).unwrap()];
    for o in &outras {
        dids.push(decision_id(o).unwrap());
    }
    let mut cids: Vec<_> = dids.iter().map(|x| client_order_id(x).unwrap()).collect();
    let n = dids.len();
    dids.sort();
    dids.dedup();
    cids.sort();
    cids.dedup();
    assert_eq!(dids.len(), n);
    assert_eq!(cids.len(), n);
    // Mesma decisão → mesmos ids.
    assert_eq!(
        decision_id(&base).unwrap(),
        decision_id(&decisao()).unwrap()
    );
}

#[test]
fn stop_na_corretora_sai_da_decisao_da_entrada_de_futuros() {
    let mut entrada = decisao();
    entrada.mercado = Mercado::Futuros;
    let s = decisao_stop_corretora(&entrada).unwrap();
    assert_eq!(
        decision_id(&s).unwrap().como_str(),
        "v1|demo|principal|futuros|BTC/USDT|2026-12-29T10:00:00.000Z|venda|stop_corretora"
    );
    assert_eq!(
        Decisao {
            lado: LadoOrdem::Venda,
            finalidade: Finalidade::StopCorretora,
            ..entrada.clone()
        },
        s
    );
    // Sempre o mesmo, e diferente do stop local e da saída no mesmo candle e lado.
    let cid = client_order_id(&decision_id(&s).unwrap()).unwrap();
    assert_eq!(
        cid,
        client_order_id(&decision_id(&decisao_stop_corretora(&entrada).unwrap()).unwrap()).unwrap()
    );
    for f in [Finalidade::Stop, Finalidade::Saida] {
        let outra = Decisao {
            finalidade: f,
            ..s.clone()
        };
        assert_ne!(client_order_id(&decision_id(&outra).unwrap()).unwrap(), cid);
    }
    // Vendida: o stop é de compra.
    entrada.lado = LadoOrdem::Venda;
    assert_eq!(
        decisao_stop_corretora(&entrada).unwrap().lado,
        LadoOrdem::Compra
    );
    // Só de entrada de futuros.
    let mut spot = decisao();
    assert!(matches!(
        decisao_stop_corretora(&spot),
        Err(ErroMotor::DecisaoInvalida(_))
    ));
    spot.mercado = Mercado::Futuros;
    for f in [
        Finalidade::Saida,
        Finalidade::Stop,
        Finalidade::StopCorretora,
    ] {
        spot.finalidade = f;
        assert!(decisao_stop_corretora(&spot).is_err(), "{f:?}");
    }
}

#[test]
fn conta_com_separador_ou_espaco_e_recusada() {
    for conta in ["", "a|b", "a b", "ção"] {
        let mut x = decisao();
        x.conta = conta.into();
        assert!(
            matches!(decision_id(&x), Err(ErroMotor::DecisaoInvalida(_))),
            "{conta:?}"
        );
    }
}

// --- emissão ---------------------------------------------------------------------------------

#[test]
fn aceita_com_fill_total() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    assert_eq!(
        r,
        ResultadoEmissao::Aceita {
            decision_id: did(),
            estado: EstadoOrdem::Preenchida,
            fills_novos: 1
        }
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(estado(&b), EstadoOrdem::Preenchida);
    let o = b.ordem(&did()).unwrap().unwrap();
    assert_eq!(o.qtd_executada, d("0.01"));
    assert_eq!(o.id_ordem_corretora.as_deref(), Some("o-1"));
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "BTC")
            .unwrap(),
        d("0.01")
    );
    // O que foi à corretora é o que foi gravado.
    let enviada = &f.ordens()[0];
    assert_eq!(enviada.client_order_id, client_order_id(&did()).unwrap());
    assert_eq!(enviada.qtd, d("0.01"));
    assert_eq!(b.reserva(&did()).unwrap().unwrap().valor, d("500"));
}

#[test]
fn mesma_decisao_de_novo_nao_chama_a_corretora() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    let r = emitir(&mut b, &f, "binance", &pedido(), t(1)).unwrap();
    assert_eq!(
        r,
        ResultadoEmissao::JaExistia {
            decision_id: did(),
            estado: EstadoOrdem::Preenchida
        }
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(b.total_tentativas_envio().unwrap(), 1);
}

#[test]
fn aceita_e_timeout_fica_incerta_e_nao_reenvia_nem_apos_reinicio() {
    let p = Pasta::nova();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
        assert!(matches!(r, ResultadoEmissao::Incerta { .. }));
        assert_eq!(estado(&b), EstadoOrdem::Incerta);
        assert_eq!(
            b.tentativas_envio(&did()).unwrap()[0].resultado,
            Some(ResultadoEnvio::Desconhecido)
        );
    }
    // Reinício: nova conexão; o laço recalcula a mesma decisão e tenta emitir.
    let mut b = Banco::abrir(&p.banco()).unwrap();
    let r = emitir(&mut b, &f, "binance", &pedido(), t(60)).unwrap();
    assert_eq!(
        r,
        ResultadoEmissao::JaExistia {
            decision_id: did(),
            estado: EstadoOrdem::Incerta
        }
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.ordens().len(), 1, "a corretora tem uma ordem só");
    // A reserva continua ativa até a reconciliação.
    assert_eq!(b.reserva(&did()).unwrap().unwrap().estado, "ATIVA");
}

#[test]
fn queda_depois_de_em_envio_nao_reenvia() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    // Simula a queda: intenção e EM_ENVIO gravados, processo morreu antes da resposta.
    let did = did();
    let i = Intencao::nova(NovaIntencao {
        decision_id: did.clone(),
        client_order_id: client_order_id(&did).unwrap(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.01"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        criada_em: t(0),
    })
    .unwrap();
    b.inserir_intencao("binance", &i, None).unwrap();
    b.iniciar_envio(&did, t(0)).unwrap();
    let r = emitir(&mut b, &f, "binance", &pedido(), t(5)).unwrap();
    assert_eq!(
        r,
        ResultadoEmissao::JaExistia {
            decision_id: did,
            estado: EstadoOrdem::EmEnvio
        }
    );
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn queda_antes_de_em_envio_segue_uma_vez() {
    // Intenção ficou em PREPARADA (nada foi à rede): a próxima emissão envia, uma vez.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let did = did();
    let mut p = pedido();
    let i = Intencao::nova(NovaIntencao {
        decision_id: did.clone(),
        client_order_id: client_order_id(&did).unwrap(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.01"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        criada_em: t(0),
    })
    .unwrap();
    b.inserir_intencao("binance", &i, None).unwrap();
    // A decisão recalculada pede outra quantidade: vale a gravada.
    p.qtd = d("0.02");
    let r = emitir(&mut b, &f, "binance", &p, t(5)).unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.ordens()[0].qtd, d("0.01"));
    emitir(&mut b, &f, "binance", &p, t(6)).unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn rejeicao_por_filtro_nao_reenvia() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::RejeitarPorFiltro);
    let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::Rejeitada { codigo: -1013, .. }
    ));
    assert_eq!(estado(&b), EstadoOrdem::Rejeitada);
    assert_eq!(b.ordem(&did()).unwrap(), None);
    // SPEC-003, aceite 3: reserva liberada (R5.D2)
    let r = b.reserva(&did()).unwrap().unwrap();
    assert_eq!((r.liberado, r.estado.as_str()), (d("500"), "LIBERADA"));
    for s in 1..4 {
        emitir(&mut b, &f, "binance", &pedido(), t(s)).unwrap();
    }
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.pendentes(), 0);
}

#[test]
fn timeout_sem_aceite_tambem_fica_incerta() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout);
    let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    assert!(matches!(r, ResultadoEmissao::Incerta { .. }));
    assert_eq!(estado(&b), EstadoOrdem::Incerta);
    emitir(&mut b, &f, "binance", &pedido(), t(1)).unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn limite_de_taxa_mata_a_decisao_sem_reenvio() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::LimiteTaxa {
        tentar_apos: Duration::from_secs(60),
    });
    let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    assert_eq!(
        r,
        ResultadoEmissao::NaoEnviada {
            decision_id: did(),
            tentar_apos: Duration::from_secs(60)
        }
    );
    assert_eq!(estado(&b), EstadoOrdem::Rejeitada);
    let tent: Vec<TentativaEnvio> = b.tentativas_envio(&did()).unwrap();
    assert_eq!(tent[0].resultado, Some(ResultadoEnvio::LimiteTaxa));
    emitir(&mut b, &f, "binance", &pedido(), t(120)).unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn parcial_grava_executado_e_fill() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarParcial { qtd: d("0.004") });
    let r = emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Parcial,
            fills_novos: 1,
            ..
        }
    ));
    assert_eq!(b.ordem(&did()).unwrap().unwrap().qtd_executada, d("0.004"));
}

#[test]
fn stop_em_futuros_fica_aberta() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    // reduceOnly: a conta precisa ter a posição comprada que o stop fecha (R8.D2).
    f.definir_posicao_futuros(&btc(), d("1"), d("50000"));
    let mut p = pedido();
    p.decisao.mercado = Mercado::Futuros;
    p.decisao.lado = LadoOrdem::Venda;
    p.decisao.finalidade = Finalidade::Stop;
    p.tipo = TipoOrdem::StopMercado {
        disparo: d("48000"),
    };
    p.reduzir_apenas = true;
    p.reserva = None;
    let r = emitir(&mut b, &f, "binance", &p, t(0)).unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Aberta,
            fills_novos: 0,
            ..
        }
    ));
}

#[test]
fn intencao_invalida_nao_grava_nem_envia() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let mut p = pedido();
    p.qtd = Decimal::ZERO;
    assert!(matches!(
        emitir(&mut b, &f, "binance", &p, t(0)),
        Err(ErroMotor::Dominio(_))
    ));
    assert_eq!(b.intencao(&did()).unwrap(), None);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn duas_conexoes_emitindo_a_mesma_decisao_enviam_uma_vez() {
    for rodada in 0..10 {
        let p = Pasta::nova();
        let caminho = p.banco();
        drop(Banco::abrir(&caminho).unwrap());
        let f = std::sync::Arc::new(falsa());
        let barreira = std::sync::Arc::new(std::sync::Barrier::new(2));
        let fios: Vec<_> = (0..2)
            .map(|_| {
                let (caminho, f, barreira) = (caminho.clone(), f.clone(), barreira.clone());
                std::thread::spawn(move || {
                    let mut b = Banco::abrir(&caminho).unwrap();
                    barreira.wait();
                    emitir(&mut b, f.as_ref(), "binance", &pedido(), t(0)).unwrap()
                })
            })
            .collect();
        let rs: Vec<_> = fios.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(f.chamadas(Metodo::CriarOrdem), 1, "rodada {rodada}");
        assert_eq!(
            rs.iter()
                .filter(|r| matches!(r, ResultadoEmissao::JaExistia { .. }))
                .count(),
            1,
            "rodada {rodada}: {rs:?}"
        );
    }
}

#[test]
fn dois_emissores_com_a_mesma_intencao_preparada_enviam_uma_vez() {
    // Ordem fixa da corrida: os dois gravam/leem a intenção em PREPARADA antes de qualquer
    // um marcar EM_ENVIO.
    let p = Pasta::nova();
    let f = falsa();
    let mut a = Banco::abrir(&p.banco()).unwrap();
    let mut b = Banco::abrir(&p.banco()).unwrap();
    let Preparo::Pronta(ia) = preparar(&mut a, "binance", &pedido(), t(0)).unwrap() else {
        panic!("a deveria preparar")
    };
    let Preparo::Pronta(ib) = preparar(&mut b, "binance", &pedido(), t(0)).unwrap() else {
        panic!("b deveria ler a intenção em PREPARADA")
    };
    assert_eq!(ia, ib);
    let ra = enviar(&mut a, &f, &ia, t(1)).unwrap();
    let rb = enviar(&mut b, &f, &ib, t(1)).unwrap();
    assert!(matches!(ra, ResultadoEmissao::Aceita { .. }));
    assert!(matches!(rb, ResultadoEmissao::JaExistia { .. }), "{rb:?}");
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

#[test]
fn resposta_de_outro_ambiente_nao_e_gravada() {
    // A corretora (mal configurada) devolve fills de produção para uma decisão demo: nada da
    // resposta é gravado e a intenção fica em EM_ENVIO para o reconciliador.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.definir_ambiente(Ambiente::Producao);
    assert!(matches!(
        emitir(&mut b, &f, "binance", &pedido(), t(0)),
        Err(ErroMotor::RespostaInconsistente(_))
    ));
    assert_eq!(estado(&b), EstadoOrdem::EmEnvio);
    assert_eq!(b.total_fills().unwrap(), 0);
    assert_eq!(b.ordem(&did()).unwrap(), None);
    assert_eq!(b.tentativas_envio(&did()).unwrap()[0].resultado, None);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    emitir(&mut b, &f, "binance", &pedido(), t(1)).unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

// --- R8.D3: decisão de volta, stop na corretora e cancelamento -----------------------------------

#[test]
fn decisao_volta_do_decision_id() {
    let mut variacoes = vec![decisao()];
    let mut x = decisao();
    x.ambiente = Ambiente::Producao;
    x.mercado = Mercado::Futuros;
    x.lado = LadoOrdem::Venda;
    x.conta = "sub-1.a_b".into();
    x.candle_em += chrono::Duration::milliseconds(123);
    variacoes.push(x.clone());
    for f in [
        Finalidade::Saida,
        Finalidade::Stop,
        Finalidade::StopCorretora,
    ] {
        variacoes.push(Decisao {
            finalidade: f,
            ..x.clone()
        });
    }
    for v in variacoes {
        assert_eq!(decisao_de(&decision_id(&v).unwrap()).unwrap(), v);
    }
    for ruim in [
        "v2|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra|entrada",
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra",
        "v1|teste|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra|entrada",
        "v1|demo|principal|margem|BTC/USDT|2026-12-29T10:00:00.000Z|compra|entrada",
        "v1|demo|principal|spot|BTCUSDT|2026-12-29T10:00:00.000Z|compra|entrada",
        "v1|demo|principal|spot|BTC/USDT|ontem|compra|entrada",
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00Z|compra|entrada",
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|doa|entrada",
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra|outra",
        "v1|demo|principal|spot|BTC/USDT|2026-12-29T10:00:00.000Z|compra|entrada|x",
    ] {
        assert!(
            matches!(
                decisao_de(&DecisionId::novo(ruim).unwrap()),
                Err(ErroMotor::DecisaoInvalida(_))
            ),
            "{ruim}"
        );
    }
}

/// Entrada de futuros comprada de 0,01 preenchida, com stop gravado em 48000.
fn entrada_futuros(b: &mut Banco, f: &ExchangeFalsa) -> Decisao {
    let mut p = pedido();
    p.decisao.mercado = Mercado::Futuros;
    let r = emitir_entrada(
        b,
        f,
        "binance",
        &p,
        &Protecao {
            stop: d("48000"),
            alvo: None,
        },
        |_| Ok::<(), String>(()),
        t(0),
    )
    .unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    p.decisao
}

fn pedido_stop(entrada: &Decisao, qtd: &str, disparo: &str) -> PedidoEmissao {
    PedidoEmissao {
        decisao: decisao_stop_corretora(entrada).unwrap(),
        tipo: TipoOrdem::StopMercado {
            disparo: d(disparo),
        },
        qtd: d(qtd),
        reduzir_apenas: true,
        versao_politica: "risco-v1".into(),
        reserva: None,
    }
}

#[test]
fn stop_na_corretora_e_gravado_com_a_entrada_e_enviado_uma_vez() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let e = entrada_futuros(&mut b, &f);
    let did_e = decision_id(&e).unwrap();
    // Recusa do armazenamento (disparo diferente): nada gravado nem enviado.
    let r = emitir_stop_corretora(
        &mut b,
        &f,
        "binance",
        &did_e,
        &pedido_stop(&e, "0.01", "1"),
        t(1),
    )
    .unwrap();
    assert!(matches!(r, ResultadoEmissao::Recusada { .. }), "{r:?}");
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    let p = pedido_stop(&e, "0.01", "48000");
    let r = emitir_stop_corretora(&mut b, &f, "binance", &did_e, &p, t(1)).unwrap();
    assert!(
        matches!(
            r,
            ResultadoEmissao::Aceita {
                estado: EstadoOrdem::Aberta,
                fills_novos: 0,
                ..
            }
        ),
        "{r:?}"
    );
    let g = b.stop_da_entrada(&did_e).unwrap().unwrap();
    assert_eq!(g.intencao.decision_id(), &decision_id(&p.decisao).unwrap());
    let o = f.ordens().last().unwrap().clone();
    assert_eq!(o.client_order_id, *g.intencao.client_order_id());
    assert_eq!(
        o.tipo,
        TipoOrdem::StopMercado {
            disparo: d("48000")
        }
    );
    // De novo: nenhuma chamada.
    let r = emitir_stop_corretora(&mut b, &f, "binance", &did_e, &p, t(2)).unwrap();
    assert!(matches!(
        r,
        ResultadoEmissao::JaExistia {
            estado: EstadoOrdem::Aberta,
            ..
        }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    // Outra finalidade não passa por aqui.
    let mut errada = p.clone();
    errada.decisao.finalidade = Finalidade::Stop;
    assert!(emitir_stop_corretora(&mut b, &f, "binance", &did_e, &errada, t(2)).is_err());
}

#[test]
fn stop_gravado_e_nao_enviado_e_retomado_uma_vez() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let e = entrada_futuros(&mut b, &f);
    let did_e = decision_id(&e).unwrap();
    let p = pedido_stop(&e, "0.01", "48000");
    // A queda entre gravar e enviar: grava direto, como o emissor faria.
    let did_s = decision_id(&p.decisao).unwrap();
    let i = Intencao::nova(NovaIntencao {
        decision_id: did_s.clone(),
        client_order_id: client_order_id(&did_s).unwrap(),
        ambiente: p.decisao.ambiente,
        conta: p.decisao.conta.clone(),
        mercado: p.decisao.mercado,
        simbolo: p.decisao.simbolo.clone(),
        lado: p.decisao.lado,
        tipo: p.tipo,
        qtd: p.qtd,
        reduzir_apenas: true,
        versao_politica: p.versao_politica.clone(),
        criada_em: t(1),
    })
    .unwrap();
    b.inserir_stop_da_entrada("binance", &did_e, &i).unwrap();
    let r = emitir_stop_corretora(&mut b, &f, "binance", &did_e, &p, t(2)).unwrap();
    assert!(matches!(r, ResultadoEmissao::Aceita { .. }), "{r:?}");
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
    emitir_stop_corretora(&mut b, &f, "binance", &did_e, &p, t(3)).unwrap();
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 2);
}

/// Stop aberto na corretora para a entrada de futuros; devolve o id dele.
fn stop_aberto(b: &mut Banco, f: &ExchangeFalsa) -> DecisionId {
    let e = entrada_futuros(b, f);
    let p = pedido_stop(&e, "0.01", "48000");
    emitir_stop_corretora(b, f, "binance", &decision_id(&e).unwrap(), &p, t(1)).unwrap();
    decision_id(&p.decisao).unwrap()
}

#[test]
fn cancelamento_e_pelo_id_do_stop_uma_vez_e_nao_toca_ordem_manual() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let s = stop_aberto(&mut b, &f);
    let manual = f.ordem_manual_aberta(&btc(), LadoOrdem::Venda, "LIMIT", d("1"), Some(d("60000")));
    let r = cancelar(&mut b, &f, "binance", &s, t(5)).unwrap();
    assert_eq!(
        r,
        ResultadoCancelamento::Cancelada {
            estado: EstadoOrdem::Cancelada
        }
    );
    assert_eq!(
        b.intencao(&s).unwrap().unwrap().intencao.estado(),
        EstadoOrdem::Cancelada
    );
    let tc = b.tentativa_cancelamento(&s).unwrap().unwrap();
    assert_eq!(tc.resultado, Some(ResultadoEnvio::Aceita));
    // A ordem manual continua lá; o cancelamento foi um só, pelo id do stop.
    let abertas = f.ordens_abertas_da_conta(&btc()).unwrap();
    assert_eq!(abertas, vec![manual]);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
    // De novo (outro ciclo, outro processo): nenhuma chamada.
    assert_eq!(
        cancelar(&mut b, &f, "binance", &s, t(6)).unwrap(),
        ResultadoCancelamento::JaTentado
    );
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
    // Outra venue: erro, sem chamada.
    assert!(cancelar(&mut b, &f, "outra", &s, t(6)).is_err());
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
}

#[test]
fn cancelamento_incerto_recusado_ou_limitado_nao_se_repete() {
    use autotrade_exchange::Cancelamento;
    for (modo, esperado) in [
        (Cancelamento::Timeout, "incerta"),
        (Cancelamento::CancelarETimeout, "incerta"),
    ] {
        let mut b = Banco::em_memoria().unwrap();
        let f = falsa();
        let s = stop_aberto(&mut b, &f);
        f.programar_cancelamento(modo);
        let r = cancelar(&mut b, &f, "binance", &s, t(5)).unwrap();
        assert!(
            matches!(r, ResultadoCancelamento::Incerta { .. }),
            "{esperado}: {r:?}"
        );
        assert_eq!(
            b.intencao(&s).unwrap().unwrap().intencao.estado(),
            EstadoOrdem::Aberta,
            "o acompanhamento decide"
        );
        assert_eq!(
            b.tentativa_cancelamento(&s).unwrap().unwrap().resultado,
            Some(ResultadoEnvio::Desconhecido)
        );
        assert_eq!(
            cancelar(&mut b, &f, "binance", &s, t(6)).unwrap(),
            ResultadoCancelamento::JaTentado
        );
        assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
    }
    // Limite de taxa: nada enviado, e nenhuma tentativa nova.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let s = stop_aberto(&mut b, &f);
    f.programar_cancelamento(Cancelamento::LimiteTaxa {
        tentar_apos: Duration::from_secs(30),
    });
    assert_eq!(
        cancelar(&mut b, &f, "binance", &s, t(5)).unwrap(),
        ResultadoCancelamento::NaoEnviada {
            tentar_apos: Duration::from_secs(30)
        }
    );
    let tc = b.tentativa_cancelamento(&s).unwrap().unwrap();
    assert_eq!(tc.resultado, Some(ResultadoEnvio::LimiteTaxa));
    assert_eq!(
        b.intencao(&s).unwrap().unwrap().intencao.estado(),
        EstadoOrdem::Aberta
    );
    assert_eq!(
        cancelar(&mut b, &f, "binance", &s, t(6)).unwrap(),
        ResultadoCancelamento::JaTentado
    );
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
    // Recusa da corretora (a ordem já não está viva lá).
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let s = stop_aberto(&mut b, &f);
    let cid = b
        .intencao(&s)
        .unwrap()
        .unwrap()
        .intencao
        .client_order_id()
        .clone();
    f.forcar_estado(&btc(), &cid, autotrade_exchange::EstadoRemoto::Expirada)
        .unwrap();
    let r = cancelar(&mut b, &f, "binance", &s, t(5)).unwrap();
    assert!(
        matches!(r, ResultadoCancelamento::Rejeitada { codigo: -2011, .. }),
        "{r:?}"
    );
    assert_eq!(
        b.tentativa_cancelamento(&s).unwrap().unwrap().resultado,
        Some(ResultadoEnvio::Rejeitada)
    );
    // Intenção que não está viva: erro, sem chamada.
    let e = decision_id(&{
        let mut p = pedido();
        p.decisao.mercado = Mercado::Futuros;
        p.decisao
    })
    .unwrap();
    assert!(cancelar(&mut b, &f, "binance", &e, t(6)).is_err());
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 1);
}

/// Corretora cuja resposta ao cancelamento é de outra ordem.
type Troca = fn(&mut autotrade_exchange::OrdemRemota);
struct CancelaOutra<'a>(&'a ExchangeFalsa, Troca);

impl Exchange for CancelaOutra<'_> {
    fn criar_ordem(
        &self,
        p: &autotrade_exchange::PedidoOrdem,
    ) -> Result<autotrade_exchange::RespostaOrdem, ErroEnvio> {
        self.0.criar_ordem(p)
    }
    fn consultar_ordem_por_client_id(
        &self,
        s: &Simbolo,
        id: &ClientOrderId,
    ) -> Result<Option<autotrade_exchange::OrdemRemota>, autotrade_exchange::ErroConsulta> {
        self.0.consultar_ordem_por_client_id(s, id)
    }
    fn ordens_abertas(
        &self,
        s: &Simbolo,
    ) -> Result<Vec<autotrade_exchange::OrdemRemota>, autotrade_exchange::ErroConsulta> {
        self.0.ordens_abertas(s)
    }
    fn negocios(
        &self,
        s: &Simbolo,
        c: &autotrade_exchange::Cursor,
    ) -> Result<Vec<autotrade_dominio::Fill>, autotrade_exchange::ErroConsulta> {
        self.0.negocios(s, c)
    }
    fn saldos(&self) -> Result<Vec<autotrade_exchange::Saldo>, autotrade_exchange::ErroConsulta> {
        self.0.saldos()
    }
    fn cancelar_ordem(
        &self,
        s: &Simbolo,
        id: &ClientOrderId,
    ) -> Result<autotrade_exchange::RespostaCancelamento, ErroEnvio> {
        let mut r = self.0.cancelar_ordem(s, id)?;
        (self.1)(&mut r.ordem);
        Ok(r)
    }
    fn candles(
        &self,
        s: &Simbolo,
        tf: autotrade_dominio::config::Timeframe,
        n: usize,
    ) -> Result<Vec<autotrade_dominio::Candle>, autotrade_exchange::ErroConsulta> {
        self.0.candles(s, tf, n)
    }
    fn regras_simbolo(
        &self,
        s: &Simbolo,
    ) -> Result<autotrade_exchange::RegrasSimbolo, autotrade_exchange::ErroConsulta> {
        self.0.regras_simbolo(s)
    }
    fn preco(&self, s: &Simbolo) -> Result<Decimal, autotrade_exchange::ErroConsulta> {
        self.0.preco(s)
    }
}

#[test]
fn cancelamento_com_resposta_de_outra_ordem_e_incerto() {
    let casos: [(&str, Troca); 2] = [
        ("client id", |o| {
            o.client_order_id = ClientOrderId::novo("lat1-outra").unwrap()
        }),
        ("símbolo", |o| {
            o.simbolo = Simbolo::novo("ETH", "USDT").unwrap()
        }),
    ];
    for (nome, mudar) in casos {
        let mut b = Banco::em_memoria().unwrap();
        let f = falsa();
        let s = stop_aberto(&mut b, &f);
        let r = cancelar(&mut b, &CancelaOutra(&f, mudar), "binance", &s, t(5)).unwrap();
        assert!(
            matches!(r, ResultadoCancelamento::Incerta { .. }),
            "{nome}: {r:?}"
        );
        assert_eq!(
            b.intencao(&s).unwrap().unwrap().intencao.estado(),
            EstadoOrdem::Aberta,
            "{nome}: o acompanhamento decide"
        );
        assert_eq!(
            b.tentativa_cancelamento(&s).unwrap().unwrap().resultado,
            Some(ResultadoEnvio::Desconhecido),
            "{nome}"
        );
    }
}
