use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use autotrade_dominio::{Ambiente, LadoOrdem, Mercado, NovaIntencao, Simbolo, TipoOrdem};
use chrono::TimeZone;
use rusqlite::Connection;

use super::*;

/// Pasta temporária própria do teste, apagada no fim.
struct Pasta(PathBuf);

impl Pasta {
    fn nova() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "autotrade-armaz-{}-{}",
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
    Utc.timestamp_opt(1_767_000_000 + seg, 123_456_789).unwrap()
}

fn btc() -> Simbolo {
    Simbolo::novo("BTC", "USDT").unwrap()
}

fn cid1() -> ClientOrderId {
    ClientOrderId::novo("c1").unwrap()
}

fn did(s: &str) -> DecisionId {
    DecisionId::novo(s).unwrap()
}

fn nova(decisao: &str, cid: &str) -> NovaIntencao {
    NovaIntencao {
        decision_id: did(decisao),
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.00012345"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        criada_em: t(0),
    }
}

fn intencao(decisao: &str, cid: &str) -> Intencao {
    Intencao::nova(nova(decisao, cid)).unwrap()
}

fn reserva(valor: &str) -> NovaReserva {
    NovaReserva {
        ativo: "USDT".into(),
        valor: d(valor),
    }
}

fn fill(id_negocio: &str, lado: LadoOrdem, qtd: &str, preco: &str) -> Fill {
    Fill {
        venue: "binance".into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        id_negocio: id_negocio.into(),
        id_ordem: "o-1".into(),
        client_order_id: ClientOrderId::novo("c1").unwrap(),
        lado,
        qtd: d(qtd),
        preco: d(preco),
        comissao: Decimal::ZERO,
        ativo_comissao: "USDT".into(),
        pnl_realizado: Decimal::ZERO,
        em: t(5),
    }
}

fn estado(b: &Banco, decisao: &str) -> EstadoOrdem {
    b.intencao(&did(decisao))
        .unwrap()
        .unwrap()
        .intencao
        .estado()
}

// --- abertura e migrações --------------------------------------------------------------------

#[test]
fn arquivo_abre_em_wal_e_migra_uma_vez() {
    let p = Pasta::nova();
    let b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.modo_diario().unwrap().to_lowercase(), "wal");
    assert_eq!(b.versao_esquema().unwrap(), migracoes::ultima_versao());
    drop(b);
    let b = Banco::abrir(&p.banco()).unwrap();
    let n: i64 = b
        .conexao()
        .query_row("SELECT COUNT(*) FROM migracoes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, migracoes::ultima_versao());
    let fk: i64 = b
        .conexao()
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fk, 1);
}

#[test]
fn migracoes_comecam_em_1_e_crescem_de_1_em_1() {
    for (i, (v, _)) in migracoes::MIGRACOES.iter().enumerate() {
        assert_eq!(*v, i as i64 + 1);
    }
}

#[test]
fn banco_de_versao_mais_nova_e_recusado() {
    let p = Pasta::nova();
    let b = Banco::abrir(&p.banco()).unwrap();
    b.conexao()
        .execute(
            "INSERT INTO migracoes (versao, aplicada_em) VALUES (999, 'x')",
            [],
        )
        .unwrap();
    drop(b);
    match Banco::abrir(&p.banco()) {
        Err(ErroArmazenamento::EsquemaMaisNovo { banco: 999, .. }) => {}
        outro => panic!("esperava EsquemaMaisNovo, veio {outro:?}"),
    }
}

// --- intenções -------------------------------------------------------------------------------

#[test]
fn intencao_ida_e_volta_exata() {
    let mut b = Banco::em_memoria().unwrap();
    let mut n = nova("d1", "c1");
    n.mercado = Mercado::Futuros;
    n.lado = LadoOrdem::Venda;
    n.reduzir_apenas = true;
    n.tipo = TipoOrdem::StopMercado {
        disparo: d("48123.10"),
    };
    let i = Intencao::nova(n).unwrap();
    b.inserir_intencao("binance", &i, None).unwrap();
    let g = b.intencao(&did("d1")).unwrap().unwrap();
    assert_eq!(g.venue, "binance");
    assert_eq!(g.intencao, i);
    assert_eq!(g.intencao.criada_em(), t(0)); // nanossegundos preservados
    assert_eq!(g.intencao.qtd().to_string(), "0.00012345");
    assert_eq!(b.intencao(&did("outra")).unwrap(), None);
    let por_cid = b
        .intencao_por_client_id(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Futuros,
            &ClientOrderId::novo("c1").unwrap(),
        )
        .unwrap()
        .unwrap();
    assert_eq!(por_cid.intencao, i);
    assert_eq!(
        b.intencao_por_client_id(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &ClientOrderId::novo("c1").unwrap(),
        )
        .unwrap(),
        None
    );
}

#[test]
fn decisao_ou_client_id_repetidos_sao_recusados() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), Some(&reserva("10")))
        .unwrap();
    assert!(matches!(
        b.inserir_intencao("binance", &intencao("d1", "c2"), Some(&reserva("10"))),
        Err(ErroArmazenamento::Duplicada(_))
    ));
    assert!(matches!(
        b.inserir_intencao("binance", &intencao("d2", "c1"), Some(&reserva("10"))),
        Err(ErroArmazenamento::Duplicada(_))
    ));
    // A reserva da tentativa recusada não ficou gravada (mesma transação).
    let n: i64 = b
        .conexao()
        .query_row("SELECT COUNT(*) FROM reservas", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1);
    // O mesmo client id em outra conta ou outra venue é outra chave.
    let mut outra = nova("d3", "c1");
    outra.conta = "secundaria".into();
    b.inserir_intencao("binance", &Intencao::nova(outra).unwrap(), None)
        .unwrap();
    b.inserir_intencao("outra-venue", &intencao("d4", "c1"), None)
        .unwrap();
}

#[test]
fn reserva_nasce_com_a_intencao() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), Some(&reserva("20")))
        .unwrap();
    assert_eq!(
        b.reserva(&did("d1")).unwrap(),
        Some(Reserva {
            ativo: "USDT".into(),
            valor: d("20"),
            liberado: Decimal::ZERO,
            convertido: Decimal::ZERO,
            devolvido: Decimal::ZERO,
            estado: "ATIVA".into(),
        })
    );
    assert!(matches!(
        b.inserir_intencao("binance", &intencao("d2", "c2"), Some(&reserva("0"))),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert_eq!(b.intencao(&did("d2")).unwrap(), None);
    let mut i = intencao("d3", "c3");
    i.transicionar(EstadoOrdem::EmEnvio).unwrap();
    assert!(matches!(
        b.inserir_intencao("binance", &i, None),
        Err(ErroArmazenamento::Invalida(_))
    ));
}

#[test]
fn transicoes_passam_pelo_dominio() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    // PREPARADA → ABERTA não existe na tabela.
    assert!(matches!(
        b.transicionar(&did("d1"), EstadoOrdem::Aberta, t(1)),
        Err(ErroArmazenamento::Dominio(
            ErroDominio::TransicaoInvalida { .. }
        ))
    ));
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Preparada);
    // EM_ENVIO só por iniciar_envio.
    assert!(matches!(
        b.transicionar(&did("d1"), EstadoOrdem::EmEnvio, t(1)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    assert_eq!(
        b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(2))
            .unwrap(),
        Transicao::Mudou {
            de: EstadoOrdem::EmEnvio,
            para: EstadoOrdem::Incerta
        }
    );
    assert_eq!(
        b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(3))
            .unwrap(),
        Transicao::SemMudanca
    );
    let g = b.intencao(&did("d1")).unwrap().unwrap();
    assert_eq!(g.atualizada_em, t(2)); // SemMudanca não regrava
    b.transicionar(&did("d1"), EstadoOrdem::Preenchida, t(4))
        .unwrap();
    // Terminal não reabre.
    assert!(
        b.transicionar(&did("d1"), EstadoOrdem::Aberta, t(5))
            .is_err()
    );
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Preenchida);
    assert!(matches!(
        b.transicionar(&did("nao-existe"), EstadoOrdem::Aberta, t(5)),
        Err(ErroArmazenamento::NaoEncontrada(_))
    ));
}

#[test]
fn um_envio_por_intencao() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    assert_eq!(estado(&b, "d1"), EstadoOrdem::EmEnvio);
    assert!(b.iniciar_envio(&did("d1"), t(2)).is_err());
    assert_eq!(b.total_tentativas_envio().unwrap(), 1);
    b.concluir_envio(&did("d1"), ResultadoEnvio::Desconhecido, "timeout", t(3))
        .unwrap();
    assert!(
        b.concluir_envio(&did("d1"), ResultadoEnvio::Aceita, "", t(4))
            .is_err()
    );
    assert_eq!(
        b.tentativas_envio(&did("d1")).unwrap(),
        vec![TentativaEnvio {
            iniciada_em: t(1),
            resultado: Some(ResultadoEnvio::Desconhecido),
            detalhe: Some("timeout".into()),
            concluida_em: Some(t(3)),
        }]
    );
    // Depois de INCERTA também não há segundo envio.
    b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(5))
        .unwrap();
    assert!(b.iniciar_envio(&did("d1"), t(6)).is_err());
    assert_eq!(b.total_tentativas_envio().unwrap(), 1);
}

#[test]
fn gatilhos_barram_quem_burla_a_api() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    let c = b.conexao();
    // Segunda tentativa direto no SQL: UNIQUE (intencao_id).
    assert!(
        c.execute(
            "INSERT INTO tentativas_envio (intencao_id, iniciada_em)
             SELECT id, 'x' FROM intencoes WHERE decision_id = 'd1'",
            [],
        )
        .is_err()
    );
    assert!(c.execute("DELETE FROM tentativas_envio", []).is_err());
    assert!(
        c.execute(
            "UPDATE intencoes SET qtd = '1' WHERE decision_id = 'd1'",
            []
        )
        .is_err()
    );
    assert!(
        c.execute(
            "UPDATE intencoes SET estado = 'QUALQUER' WHERE decision_id = 'd1'",
            []
        )
        .is_err()
    );
    assert!(c.execute("DELETE FROM intencoes", []).is_err());
    c.execute(
        "UPDATE intencoes SET estado = 'PREENCHIDA' WHERE decision_id = 'd1'",
        [],
    )
    .unwrap();
    assert!(
        c.execute(
            "UPDATE intencoes SET estado = 'ABERTA' WHERE decision_id = 'd1'",
            []
        )
        .is_err()
    );
    b.registrar_fill(&fill("f1", LadoOrdem::Compra, "1", "10"))
        .unwrap();
    let c = b.conexao();
    assert!(c.execute("UPDATE fills SET qtd = '2'", []).is_err());
    assert!(c.execute("DELETE FROM fills", []).is_err());
    assert!(c.execute("UPDATE lancamentos SET valor = '0'", []).is_err());
    assert!(c.execute("DELETE FROM lancamentos", []).is_err());
}

#[test]
fn lista_por_estado_em_ordem_de_gravacao() {
    let mut b = Banco::em_memoria().unwrap();
    for (dd, cid) in [("d1", "c1"), ("d2", "c2"), ("d3", "c3"), ("d4", "c4")] {
        b.inserir_intencao("binance", &intencao(dd, cid), None)
            .unwrap();
    }
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    b.iniciar_envio(&did("d2"), t(1)).unwrap();
    b.iniciar_envio(&did("d3"), t(1)).unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(2))
        .unwrap();
    b.transicionar(&did("d2"), EstadoOrdem::Preenchida, t(2))
        .unwrap();
    let pend = b
        .intencoes_nos_estados(&[EstadoOrdem::EmEnvio, EstadoOrdem::Incerta])
        .unwrap();
    let ids: Vec<_> = pend
        .iter()
        .map(|g| g.intencao.decision_id().como_str().to_owned())
        .collect();
    assert_eq!(ids, ["d1", "d3"]);
    assert!(
        b.intencoes_nos_estados(&[EstadoOrdem::EmConciliacao])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn dado_gravado_invalido_vira_corrompido() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    // O gatilho impede mudar qtd; desliga-o só neste teste para simular arquivo danificado.
    b.conexao()
        .execute_batch(
            "DROP TRIGGER intencoes_campos_imutaveis;
             UPDATE intencoes SET qtd = 'abc' WHERE decision_id = 'd1';",
        )
        .unwrap();
    assert!(matches!(
        b.intencao(&did("d1")),
        Err(ErroArmazenamento::Corrompido(_))
    ));
}

// --- ordens ----------------------------------------------------------------------------------

#[test]
fn ordem_so_cresce_e_nao_troca_de_id() {
    let mut b = Banco::em_memoria().unwrap();
    let mut n = nova("d1", "c1");
    n.qtd = d("0.01");
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    assert_eq!(b.ordem(&did("d1")).unwrap(), None);
    b.gravar_ordem(&did("d1"), None, Decimal::ZERO, t(1))
        .unwrap();
    let o = b
        .gravar_ordem(&did("d1"), Some("o-1"), d("0.004"), t(2))
        .unwrap();
    assert_eq!(o.id_ordem_corretora.as_deref(), Some("o-1"));
    // Resposta antiga (menos executado, sem id) não desfaz.
    let o = b.gravar_ordem(&did("d1"), None, d("0.002"), t(3)).unwrap();
    assert_eq!(o.qtd_executada, d("0.004"));
    assert_eq!(o.id_ordem_corretora.as_deref(), Some("o-1"));
    assert_eq!(b.ordem(&did("d1")).unwrap(), Some(o));
    assert!(matches!(
        b.gravar_ordem(&did("d1"), Some("o-2"), d("0.004"), t(4)),
        Err(ErroArmazenamento::Corrompido(_))
    ));
    assert!(matches!(
        b.gravar_ordem(&did("d1"), Some("o-1"), d("0.02"), t(4)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert!(matches!(
        b.gravar_ordem(&did("nao-existe"), None, Decimal::ZERO, t(4)),
        Err(ErroArmazenamento::NaoEncontrada(_))
    ));
}

// --- fills e lançamentos ---------------------------------------------------------------------

#[test]
fn fill_repetido_conta_uma_vez() {
    let mut b = Banco::em_memoria().unwrap();
    let f = fill("f1", LadoOrdem::Compra, "0.01", "50000");
    assert!(b.registrar_fill(&f).unwrap());
    assert!(!b.registrar_fill(&f).unwrap());
    assert!(!b.registrar_fill(&f).unwrap());
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(b.lancamentos().unwrap().len(), 2);
    assert_eq!(
        b.fills_da_ordem(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &cid1()
        )
        .unwrap(),
        vec![f.clone()]
    );
    // A busca não mistura ambiente nem mercado.
    let mut prod = f.clone();
    prod.ambiente = Ambiente::Producao;
    assert!(b.registrar_fill(&prod).unwrap());
    let mut fut = f.clone();
    fut.mercado = Mercado::Futuros;
    assert!(b.registrar_fill(&fut).unwrap());
    assert_eq!(
        b.fills_da_ordem(
            "binance",
            Ambiente::Producao,
            "principal",
            Mercado::Spot,
            &cid1()
        )
        .unwrap(),
        vec![prod]
    );
    assert_eq!(
        b.fills_da_ordem(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Futuros,
            &cid1()
        )
        .unwrap(),
        vec![fut]
    );
    assert_eq!(b.total_fills().unwrap(), 3);
    // Mesmo id de negócio em outra conta é outro negócio.
    let mut g = f.clone();
    g.conta = "secundaria".into();
    assert!(b.registrar_fill(&g).unwrap());
    assert_eq!(b.total_fills().unwrap(), 4);
}

#[test]
fn lancamentos_do_spot_e_taxa_em_terceiro_ativo() {
    let mut b = Banco::em_memoria().unwrap();
    let mut compra = fill("f1", LadoOrdem::Compra, "0.01", "50000");
    compra.comissao = d("0.0003");
    compra.ativo_comissao = "BNB".into();
    b.registrar_fill(&compra).unwrap();
    let mut venda = fill("f2", LadoOrdem::Venda, "0.004", "51000");
    venda.comissao = d("0.204");
    b.registrar_fill(&venda).unwrap();
    let s = |ativo| {
        b.saldo_lancado("binance", Ambiente::Demo, "principal", ativo)
            .unwrap()
    };
    assert_eq!(s("BTC"), d("0.006"));
    assert_eq!(s("USDT"), d("-500") + d("204") - d("0.204"));
    assert_eq!(s("BNB"), d("-0.0003"));
    let l = b.lancamentos().unwrap();
    assert_eq!(l.len(), 6);
    assert_eq!(
        l.iter().filter(|l| l.motivo == "taxa").count(),
        2,
        "a taxa tem lançamento próprio (R10)"
    );
    assert!(l[0].origem.contains("/f1"));
    // Outra conta não entra no saldo.
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "secundaria", "BTC")
            .unwrap(),
        Decimal::ZERO
    );
}

#[test]
fn futuros_lanca_so_a_taxa_por_enquanto() {
    let mut b = Banco::em_memoria().unwrap();
    let mut f = fill("f1", LadoOrdem::Venda, "0.01", "50000");
    f.mercado = Mercado::Futuros;
    f.comissao = d("0.2");
    b.registrar_fill(&f).unwrap();
    let l = b.lancamentos().unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].motivo, "taxa");
    assert_eq!(l[0].valor, d("-0.2"));
}

#[test]
fn fill_invalido_e_recusado() {
    let mut b = Banco::em_memoria().unwrap();
    for (qtd, preco, com) in [("0", "1", "0"), ("1", "0", "0"), ("1", "1", "-0.1")] {
        let mut f = fill("f1", LadoOrdem::Compra, qtd, preco);
        f.comissao = d(com);
        assert!(matches!(
            b.registrar_fill(&f),
            Err(ErroArmazenamento::Invalida(_))
        ));
    }
    let mut f = fill("", LadoOrdem::Compra, "1", "1");
    assert!(b.registrar_fill(&f).is_err());
    f.id_negocio = "f1".into();
    f.venue = " ".into();
    assert!(b.registrar_fill(&f).is_err());
    assert_eq!(b.total_fills().unwrap(), 0);
}

// --- cursores --------------------------------------------------------------------------------

#[test]
fn cursor_grava_e_substitui() {
    let mut b = Banco::em_memoria().unwrap();
    assert_eq!(b.cursor("negocios/binance/BTC").unwrap(), None);
    b.gravar_cursor("negocios/binance/BTC", "f-1", t(1))
        .unwrap();
    b.gravar_cursor("negocios/binance/BTC", "f-7", t(2))
        .unwrap();
    assert_eq!(
        b.cursor("negocios/binance/BTC").unwrap().as_deref(),
        Some("f-7")
    );
}

// --- reinício e concorrência -----------------------------------------------------------------

#[test]
fn tudo_sobrevive_a_nova_conexao() {
    let p = Pasta::nova();
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        b.inserir_intencao("binance", &intencao("d1", "c1"), Some(&reserva("20")))
            .unwrap();
        b.iniciar_envio(&did("d1"), t(1)).unwrap();
        b.registrar_fill(&fill("f1", LadoOrdem::Compra, "0.0001", "50000"))
            .unwrap();
        b.gravar_cursor("negocios", "f1", t(2)).unwrap();
        // Queda: a conexão some sem concluir o envio.
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    let pend = b.intencoes_nos_estados(&[EstadoOrdem::EmEnvio]).unwrap();
    assert_eq!(pend.len(), 1);
    assert_eq!(pend[0].intencao, {
        let mut i = intencao("d1", "c1");
        i.transicionar(EstadoOrdem::EmEnvio).unwrap();
        i
    });
    assert_eq!(b.tentativas_envio(&did("d1")).unwrap()[0].resultado, None);
    assert!(b.iniciar_envio(&did("d1"), t(3)).is_err());
    assert_eq!(b.total_tentativas_envio().unwrap(), 1);
    assert_eq!(b.reserva(&did("d1")).unwrap().unwrap().valor, d("20"));
    assert!(
        !b.registrar_fill(&fill("f1", LadoOrdem::Compra, "0.0001", "50000"))
            .unwrap()
    );
    assert_eq!(b.cursor("negocios").unwrap().as_deref(), Some("f1"));
}

#[test]
fn duas_conexoes_disputando_o_envio_so_uma_ganha() {
    for rodada in 0..10 {
        let p = Pasta::nova();
        let caminho = p.banco();
        Banco::abrir(&caminho)
            .unwrap()
            .inserir_intencao("binance", &intencao("d1", "c1"), None)
            .unwrap();
        let barreira = std::sync::Arc::new(std::sync::Barrier::new(2));
        let fios: Vec<_> = (0..2)
            .map(|_| {
                let caminho = caminho.clone();
                let barreira = barreira.clone();
                std::thread::spawn(move || {
                    let mut b = Banco::abrir(&caminho).unwrap();
                    barreira.wait();
                    b.iniciar_envio(&did("d1"), t(1)).is_ok()
                })
            })
            .collect();
        let ganhos = fios
            .into_iter()
            .map(|f| f.join().unwrap())
            .filter(|ok| *ok)
            .count();
        assert_eq!(ganhos, 1, "rodada {rodada}");
        assert_eq!(
            Banco::abrir(&caminho)
                .unwrap()
                .total_tentativas_envio()
                .unwrap(),
            1
        );
    }
}

// --- reconciliação (migração 2) --------------------------------------------------------------

fn em_conciliacao(b: &mut Banco, dd: &str, cid: &str) {
    b.inserir_intencao("binance", &intencao(dd, cid), None)
        .unwrap();
    b.iniciar_envio(&did(dd), t(1)).unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Incerta, t(2))
        .unwrap();
    b.transicionar(&did(dd), EstadoOrdem::EmConciliacao, t(3))
        .unwrap();
}

fn operador() -> ComandoOperador {
    ComandoOperador {
        autor: "dono".into(),
        motivo: "conferido no site da corretora: ordem não existe".into(),
    }
}

#[test]
fn banco_na_versao_1_sobe_para_a_ultima_sem_perder_dados() {
    let p = Pasta::nova();
    {
        let mut c = Connection::open(p.banco()).unwrap();
        assert_eq!(migracoes::migrar_ate(&mut c, 1).unwrap(), 1);
        c.execute(
            "INSERT INTO intencoes (decision_id, venue, ambiente, conta, mercado, simbolo, lado,
                 tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo,
                 estado, criada_em, atualizada_em)
             VALUES ('d1', 'binance', 'demo', 'principal', 'spot', 'BTC/USDT', 'compra',
                 'mercado', NULL, '0.00012345', 0, 'risco-v1', 'client_order_id', 'c1',
                 'INCERTA', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.versao_esquema().unwrap(), migracoes::ultima_versao());
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Incerta);
    b.registrar_consulta(&did("d1"), ResultadoConsulta::NaoEncontrada, "", t(5))
        .unwrap();
    assert_eq!(b.consultas(&did("d1")).unwrap().len(), 1);
}

#[test]
fn transicionar_generico_nao_rejeita_em_conciliacao() {
    let mut b = Banco::em_memoria().unwrap();
    em_conciliacao(&mut b, "d1", "c1");
    assert!(matches!(
        b.transicionar(&did("d1"), EstadoOrdem::Rejeitada, t(4)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert_eq!(estado(&b, "d1"), EstadoOrdem::EmConciliacao);
    // As outras saídas da R13 continuam pelo caminho normal.
    b.transicionar(&did("d1"), EstadoOrdem::Expirada, t(4))
        .unwrap();
    // INCERTA → REJEITADA (com prova) continua permitida pelo caminho normal.
    b.inserir_intencao("binance", &intencao("d2", "c2"), None)
        .unwrap();
    b.iniciar_envio(&did("d2"), t(1)).unwrap();
    b.transicionar(&did("d2"), EstadoOrdem::Incerta, t(2))
        .unwrap();
    b.transicionar(&did("d2"), EstadoOrdem::Rejeitada, t(3))
        .unwrap();
}

#[test]
fn operador_rejeita_em_conciliacao_com_registro() {
    let mut b = Banco::em_memoria().unwrap();
    em_conciliacao(&mut b, "d1", "c1");
    for sem in [
        ComandoOperador {
            autor: " ".into(),
            motivo: "x".into(),
        },
        ComandoOperador {
            autor: "dono".into(),
            motivo: "".into(),
        },
    ] {
        assert!(matches!(
            b.rejeitar_por_operador(&did("d1"), &sem, t(4)),
            Err(ErroArmazenamento::Invalida(_))
        ));
    }
    assert!(b.comandos_operador(&did("d1")).unwrap().is_empty());
    b.rejeitar_por_operador(&did("d1"), &operador(), t(4))
        .unwrap();
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Rejeitada);
    assert_eq!(b.comandos_operador(&did("d1")).unwrap(), vec![operador()]);
    // Só vale para EM_CONCILIACAO.
    b.inserir_intencao("binance", &intencao("d2", "c2"), None)
        .unwrap();
    assert!(matches!(
        b.rejeitar_por_operador(&did("d2"), &operador(), t(5)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert!(b.comandos_operador(&did("d2")).unwrap().is_empty());
}

#[test]
fn gatilho_exige_comando_para_rejeitar_em_conciliacao() {
    let mut b = Banco::em_memoria().unwrap();
    em_conciliacao(&mut b, "d1", "c1");
    let c = b.conexao();
    assert!(
        c.execute(
            "UPDATE intencoes SET estado = 'REJEITADA' WHERE decision_id = 'd1'",
            []
        )
        .is_err()
    );
    assert!(c.execute("DELETE FROM consultas_reconciliacao", []).is_ok()); // tabela vazia: nada a apagar
    b.registrar_consulta(&did("d1"), ResultadoConsulta::Falhou, "timeout", t(4))
        .unwrap();
    let c = b.conexao();
    assert!(
        c.execute("DELETE FROM consultas_reconciliacao", [])
            .is_err()
    );
    assert!(
        c.execute(
            "UPDATE consultas_reconciliacao SET resultado = 'ACHADA'",
            []
        )
        .is_err()
    );
}

#[test]
fn consultas_em_ordem_e_simbolo_bloqueado() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    for (s, r) in [
        (10, ResultadoConsulta::Falhou),
        (20, ResultadoConsulta::NaoEncontrada),
        (30, ResultadoConsulta::Achada),
    ] {
        b.registrar_consulta(&did("d1"), r, "", t(s)).unwrap();
    }
    assert_eq!(
        b.consultas(&did("d1")).unwrap(),
        vec![
            Consulta {
                resultado: ResultadoConsulta::Falhou,
                em: t(10)
            },
            Consulta {
                resultado: ResultadoConsulta::NaoEncontrada,
                em: t(20)
            },
            Consulta {
                resultado: ResultadoConsulta::Achada,
                em: t(30)
            },
        ]
    );
    assert!(matches!(
        b.registrar_consulta(&did("nao-existe"), ResultadoConsulta::Falhou, "", t(1)),
        Err(ErroArmazenamento::NaoEncontrada(_))
    ));

    let bloq = |b: &Banco, mercado, conta: &str| {
        b.simbolo_bloqueado("binance", Ambiente::Demo, conta, mercado, &btc())
            .unwrap()
    };
    assert!(!bloq(&b, Mercado::Spot, "principal"));
    em_conciliacao(&mut b, "d2", "c2");
    assert!(bloq(&b, Mercado::Spot, "principal"));
    assert!(!bloq(&b, Mercado::Futuros, "principal"));
    assert!(!bloq(&b, Mercado::Spot, "outra"));
    assert!(
        !b.simbolo_bloqueado(
            "binance",
            Ambiente::Producao,
            "principal",
            Mercado::Spot,
            &btc()
        )
        .unwrap()
    );
    b.transicionar(&did("d2"), EstadoOrdem::Preenchida, t(9))
        .unwrap();
    assert!(!bloq(&b, Mercado::Spot, "principal"));
}

#[test]
fn entrada_bloqueada_por_intencao_pendente_r16() {
    let mut b = Banco::em_memoria().unwrap();
    let bloq = |b: &Banco| {
        b.simbolo_bloqueado(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &btc(),
        )
        .unwrap()
    };
    b.inserir_entrada("binance", &intencao("d1", "c1"), None)
        .unwrap();
    assert!(!bloq(&b), "PREPARADA não bloqueia (nada foi à rede)");
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    assert!(bloq(&b), "EM_ENVIO bloqueia");
    assert!(matches!(
        b.inserir_entrada("binance", &intencao("d2", "c2"), Some(&reserva("10"))),
        Err(ErroArmazenamento::SimboloBloqueado(_))
    ));
    assert_eq!(b.intencao(&did("d2")).unwrap(), None);
    // A própria decisão de novo continua Duplicada (não Bloqueada).
    assert!(matches!(
        b.inserir_entrada("binance", &intencao("d1", "c1"), None),
        Err(ErroArmazenamento::Duplicada(_))
    ));
    b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(2))
        .unwrap();
    assert!(bloq(&b), "INCERTA bloqueia");
    assert!(matches!(
        b.inserir_entrada("binance", &intencao("d2", "c2"), None),
        Err(ErroArmazenamento::SimboloBloqueado(_))
    ));
    // Saídas e stops usam inserir_intencao, que não bloqueia.
    b.inserir_intencao("binance", &intencao("d3", "c3"), None)
        .unwrap();
    // Outra conta, mercado, ambiente ou venue: livre.
    let mut n = nova("d4", "c4");
    n.conta = "outra".into();
    b.inserir_entrada("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    let mut n = nova("d5", "c5");
    n.ambiente = Ambiente::Producao;
    b.inserir_entrada("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    b.inserir_entrada("outra-venue", &intencao("d6", "c6"), None)
        .unwrap();
    // Resolvida, libera.
    b.transicionar(&did("d1"), EstadoOrdem::Expirada, t(3))
        .unwrap();
    assert!(!bloq(&b));
    b.inserir_entrada("binance", &intencao("d2", "c2"), None)
        .unwrap();
}

// --- reservas (R5.D2) ------------------------------------------------------------------------

/// Entrada de 2 BTC com reserva de 20 USDT (o exemplo da R9 da SPEC-003).
fn entrada_de_2(b: &mut Banco, dd: &str, cid: &str) {
    let mut n = nova(dd, cid);
    n.qtd = d("2");
    b.inserir_entrada("binance", &Intencao::nova(n).unwrap(), Some(&reserva("20")))
        .unwrap();
}

fn fill_de(cid: &str, id_negocio: &str, qtd: &str) -> Fill {
    Fill {
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ..fill(id_negocio, LadoOrdem::Compra, qtd, "10")
    }
}

fn aberta(b: &mut Banco, dd: &str) {
    b.iniciar_envio(&did(dd), t(1)).unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Aberta, t(2)).unwrap();
}

fn res(b: &Banco, dd: &str) -> Reserva {
    b.reserva(&did(dd)).unwrap().unwrap()
}

fn reservado(b: &Banco) -> ExposicaoReservada {
    b.exposicao_reservada("binance", Ambiente::Demo, "principal", "USDT")
        .unwrap()
}

fn reserva_esperada(liberado: &str, convertido: &str, estado: &str) -> Reserva {
    Reserva {
        ativo: "USDT".into(),
        valor: d("20"),
        liberado: d(liberado),
        convertido: d(convertido),
        devolvido: Decimal::ZERO,
        estado: estado.into(),
    }
}

#[test]
fn rejeicao_libera_a_reserva_inteira() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    assert_eq!(reservado(&b).reservado, d("20"));
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Rejeitada, t(2))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("20", "0", "LIBERADA"));
    assert_eq!(res(&b, "d1").restante(), Decimal::ZERO);
    assert_eq!(
        reservado(&b),
        ExposicaoReservada {
            reservado: Decimal::ZERO,
            reservas_ativas: 0
        }
    );
}

#[test]
fn cancelamento_parcial_libera_so_o_restante_r9() {
    // reserva 20, fill de 0,5 de 2 a 10 → converte 5 e libera 15
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    assert!(b.registrar_fill(&fill_de("c1", "n1", "0.5")).unwrap());
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "5", "ATIVA"));
    assert_eq!(
        reservado(&b).reservado,
        d("20"),
        "o convertido continua comprometido enquanto a posição está aberta (P7)"
    );
    b.transicionar(&did("d1"), EstadoOrdem::Parcial, t(3))
        .unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Cancelada, t(4))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("15", "5", "CONVERTIDA"));
    assert_eq!(
        reservado(&b),
        ExposicaoReservada {
            reservado: d("5"),
            reservas_ativas: 0
        },
        "libera os 15 e os 5 da posição seguem comprometidos"
    );
}

#[test]
fn fills_convertem_aos_poucos_e_preenchida_converte_tudo() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    b.registrar_fill(&fill_de("c1", "n1", "1.2")).unwrap();
    assert_eq!(res(&b, "d1").convertido, d("12"));
    // o mesmo negócio de novo não converte duas vezes
    assert!(!b.registrar_fill(&fill_de("c1", "n1", "1.2")).unwrap());
    assert_eq!(res(&b, "d1").convertido, d("12"));
    b.registrar_fill(&fill_de("c1", "n2", "0.8")).unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "20", "ATIVA"));
    b.transicionar(&did("d1"), EstadoOrdem::Preenchida, t(3))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "20", "CONVERTIDA"));
}

#[test]
fn preenchida_sem_fills_lidos_converte_o_valor() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    b.transicionar(&did("d1"), EstadoOrdem::Preenchida, t(3))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "20", "CONVERTIDA"));
}

#[test]
fn fill_acima_da_quantidade_nao_converte_alem_do_valor() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    b.registrar_fill(&fill_de("c1", "n1", "3")).unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "20", "ATIVA"));
    assert_eq!(res(&b, "d1").restante(), Decimal::ZERO);
}

#[test]
fn fill_de_outra_ordem_ou_conta_nao_converte() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    b.registrar_fill(&fill_de("c9", "n1", "1")).unwrap();
    let mut outra_conta = fill_de("c1", "n2", "1");
    outra_conta.conta = "outra".into();
    b.registrar_fill(&outra_conta).unwrap();
    let mut producao = fill_de("c1", "n3", "1");
    producao.ambiente = Ambiente::Producao;
    b.registrar_fill(&producao).unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("0", "0", "ATIVA"));
}

#[test]
fn expirada_e_cancelada_sem_fill_liberam_tudo() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    entrada_de_2(&mut b, "d2", "c2");
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Expirada, t(2))
        .unwrap(); // R15: direto de EM_ENVIO
    aberta(&mut b, "d2");
    b.transicionar(&did("d2"), EstadoOrdem::Cancelada, t(3))
        .unwrap();
    for dd in ["d1", "d2"] {
        assert_eq!(res(&b, dd), reserva_esperada("20", "0", "LIBERADA"));
    }
}

#[test]
fn estados_intermediarios_nao_mexem_na_reserva() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    for e in [EstadoOrdem::Incerta, EstadoOrdem::EmConciliacao] {
        b.transicionar(&did("d1"), e, t(2)).unwrap();
        assert_eq!(res(&b, "d1"), reserva_esperada("0", "0", "ATIVA"));
    }
}

#[test]
fn operador_rejeitando_libera_a_reserva() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Incerta, t(2))
        .unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::EmConciliacao, t(3))
        .unwrap();
    b.rejeitar_por_operador(&did("d1"), &operador(), t(4))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("20", "0", "LIBERADA"));
}

#[test]
fn fill_atrasado_depois_do_desfecho_nao_mexe_na_reserva() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    aberta(&mut b, "d1");
    b.transicionar(&did("d1"), EstadoOrdem::Cancelada, t(3))
        .unwrap();
    // o fill é gravado (é fato da corretora), a reserva encerrada fica como estava
    assert!(b.registrar_fill(&fill_de("c1", "n1", "1")).unwrap());
    assert_eq!(res(&b, "d1"), reserva_esperada("20", "0", "LIBERADA"));
}

#[test]
fn gatilhos_protegem_a_reserva() {
    let p = Pasta::nova();
    let mut b = Banco::abrir(&p.banco()).unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    entrada_de_2(&mut b, "d2", "c2");
    b.iniciar_envio(&did("d2"), t(1)).unwrap();
    b.transicionar(&did("d2"), EstadoOrdem::Rejeitada, t(2))
        .unwrap();
    drop(b);
    let c = Connection::open(p.banco()).unwrap();
    let falha = |sql: &str| {
        let e = c.execute(sql, []).unwrap_err().to_string();
        assert!(e.contains("reserva"), "{sql}: {e}");
    };
    falha("UPDATE reservas SET valor = '999' WHERE id = 1");
    falha("UPDATE reservas SET ativo = 'BTC' WHERE id = 1");
    falha("UPDATE reservas SET conta = 'outra' WHERE id = 1");
    falha("UPDATE reservas SET estado = 'ATIVA', liberado = '0' WHERE id = 2");
    falha("UPDATE reservas SET convertido = '1' WHERE id = 2");
    falha("DELETE FROM reservas WHERE id = 1");
    // R5.D4: a devolução pode mudar depois de encerrada; a marca de entrada nunca muda
    c.execute("UPDATE reservas SET devolvido = '0' WHERE id = 2", [])
        .unwrap();
    let e = c
        .execute("UPDATE intencoes SET entrada = 0 WHERE id = 1", [])
        .unwrap_err()
        .to_string();
    assert!(e.contains("imutáveis"), "{e}");
    // a ativa ainda pode converter e liberar
    c.execute("UPDATE reservas SET convertido = '1' WHERE id = 1", [])
        .unwrap();
}

#[test]
fn entrada_avaliada_ve_o_reservado_e_recusa_sem_gravar() {
    // A conta da R5.D1 (reservado + pedido ≤ orçamento) feita dentro da transação.
    fn cabe_em_100(e: &ExposicaoReservada) -> Result<(), String> {
        if e.reservado + d("60") <= d("100") {
            Ok(())
        } else {
            Err(format!("{} + 60 > 100", e.reservado))
        }
    }
    let mut b = Banco::em_memoria().unwrap();
    let r60 = reserva("60");
    assert_eq!(
        b.inserir_entrada_avaliada("binance", &intencao("d1", "c1"), &r60, cabe_em_100)
            .unwrap(),
        Ok(())
    );
    let mut visto = None;
    let segunda = b
        .inserir_entrada_avaliada("binance", &intencao("d2", "c2"), &r60, |e| {
            visto = Some(e.clone());
            cabe_em_100(e)
        })
        .unwrap();
    assert_eq!(segunda, Err("60 + 60 > 100".to_owned()));
    assert_eq!(
        visto,
        Some(ExposicaoReservada {
            reservado: d("60"),
            reservas_ativas: 1
        })
    );
    assert_eq!(b.intencao(&did("d2")).unwrap(), None, "nada gravado");
    assert_eq!(b.reserva(&did("d2")).unwrap(), None);
    // a primeira é rejeitada, libera, e a segunda cabe
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    b.transicionar(&did("d1"), EstadoOrdem::Rejeitada, t(2))
        .unwrap();
    assert_eq!(
        b.inserir_entrada_avaliada("binance", &intencao("d2", "c2"), &r60, cabe_em_100)
            .unwrap(),
        Ok(())
    );
    assert_eq!(reservado(&b).reservado, d("60"));
}

#[test]
fn entrada_avaliada_retomada_e_duplicada_sem_decidir() {
    let mut b = Banco::em_memoria().unwrap();
    let r = reserva("60");
    b.inserir_entrada_avaliada("binance", &intencao("d1", "c1"), &r, |_| Ok::<(), ()>(()))
        .unwrap()
        .unwrap();
    let mut chamada = false;
    let e = b
        .inserir_entrada_avaliada("binance", &intencao("d1", "c1"), &r, |_| {
            chamada = true;
            Err(())
        })
        .unwrap_err();
    assert!(matches!(e, ErroArmazenamento::Duplicada(_)), "{e}");
    assert!(!chamada, "a própria reserva não pode recusar a retomada");
}

#[test]
fn entrada_avaliada_confere_r16_antes_de_decidir() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_entrada("binance", &intencao("d1", "c1"), Some(&reserva("10")))
        .unwrap();
    b.iniciar_envio(&did("d1"), t(1)).unwrap();
    let mut chamada = false;
    let e = b
        .inserir_entrada_avaliada("binance", &intencao("d2", "c2"), &reserva("10"), |_| {
            chamada = true;
            Ok::<(), ()>(())
        })
        .unwrap_err();
    assert!(matches!(e, ErroArmazenamento::SimboloBloqueado(_)), "{e}");
    assert!(!chamada);
    assert_eq!(b.intencao(&did("d2")).unwrap(), None);
}

#[test]
fn exposicao_separa_venue_ambiente_conta_e_ativo() {
    let mut b = Banco::em_memoria().unwrap();
    b.inserir_intencao("binance", &intencao("d1", "c1"), Some(&reserva("10")))
        .unwrap();
    let mut n = nova("d2", "c2");
    n.conta = "outra".into();
    b.inserir_intencao(
        "binance",
        &Intencao::nova(n).unwrap(),
        Some(&reserva("100")),
    )
    .unwrap();
    let mut n = nova("d3", "c3");
    n.ambiente = Ambiente::Producao;
    b.inserir_intencao(
        "binance",
        &Intencao::nova(n).unwrap(),
        Some(&reserva("100")),
    )
    .unwrap();
    b.inserir_intencao("outra-venue", &intencao("d4", "c4"), Some(&reserva("100")))
        .unwrap();
    let btc_reserva = NovaReserva {
        ativo: "BTC".into(),
        valor: d("1"),
    };
    b.inserir_intencao("binance", &intencao("d5", "c5"), Some(&btc_reserva))
        .unwrap();
    assert_eq!(
        reservado(&b),
        ExposicaoReservada {
            reservado: d("10"),
            reservas_ativas: 2
        }
    );
}

#[test]
fn banco_na_versao_2_sobe_com_reserva_ativa() {
    let p = Pasta::nova();
    {
        let mut c = Connection::open(p.banco()).unwrap();
        assert_eq!(migracoes::migrar_ate(&mut c, 2).unwrap(), 2);
        c.execute_batch(
            "INSERT INTO intencoes (decision_id, venue, ambiente, conta, mercado, simbolo, lado,
                 tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo,
                 estado, criada_em, atualizada_em)
             VALUES ('d1', 'binance', 'demo', 'principal', 'spot', 'BTC/USDT', 'compra',
                 'mercado', NULL, '2', 0, 'risco-v1', 'client_order_id', 'c1',
                 'INCERTA', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
             INSERT INTO reservas (intencao_id, venue, ambiente, conta, ativo, valor, estado,
                 criada_em, atualizada_em)
             VALUES (1, 'binance', 'demo', 'principal', 'USDT', '20', 'ATIVA',
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.versao_esquema().unwrap(), migracoes::ultima_versao());
    assert_eq!(reservado(&b).reservado, d("20"));
    b.transicionar(&did("d1"), EstadoOrdem::Cancelada, t(5))
        .unwrap();
    assert_eq!(res(&b, "d1"), reserva_esperada("20", "0", "LIBERADA"));
}

// --- orçamento com posição aberta (R5.D4, SPEC-002 P7) ---------------------------------------

fn entrada_de(b: &mut Banco, dd: &str, cid: &str, qtd: &str, valor: &str) {
    let mut n = nova(dd, cid);
    n.qtd = d(qtd);
    b.inserir_entrada(
        "binance",
        &Intencao::nova(n).unwrap(),
        Some(&reserva(valor)),
    )
    .unwrap();
}

/// Entrada já preenchida inteira (fill de compra de `qtd`).
fn posicao(b: &mut Banco, dd: &str, cid: &str, qtd: &str, valor: &str) {
    entrada_de(b, dd, cid, qtd, valor);
    aberta(b, dd);
    b.registrar_fill(&fill_de(cid, &format!("{cid}-e"), qtd))
        .unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Preenchida, t(3))
        .unwrap();
}

/// Saída do robô (venda, sem reserva), já aberta na corretora.
fn saida(b: &mut Banco, dd: &str, cid: &str, qtd: &str) {
    let mut n = nova(dd, cid);
    n.qtd = d(qtd);
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    aberta(b, dd);
}

fn venda(cid: &str, id_negocio: &str, qtd: &str) -> Fill {
    Fill {
        lado: LadoOrdem::Venda,
        ..fill_de(cid, id_negocio, qtd)
    }
}

/// Tenta uma entrada nova com a conta do orçamento dentro da transação.
fn cabe(b: &mut Banco, dd: &str, cid: &str, valor: &str, orcamento: &str) -> bool {
    let (v, o) = (d(valor), d(orcamento));
    b.inserir_entrada_avaliada("binance", &intencao(dd, cid), &reserva(valor), |e| {
        if e.reservado + v <= o {
            Ok(())
        } else {
            Err(())
        }
    })
    .unwrap()
    .is_ok()
}

#[test]
fn posicao_aberta_conta_no_orcamento_ate_a_saida() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    assert_eq!(res(&b, "a").estado, "CONVERTIDA");
    assert_eq!(
        reservado(&b).reservado,
        d("60"),
        "a posição compromete os 60"
    );
    assert!(!cabe(&mut b, "n1", "cn1", "60", "100"), "60 + 60 > 100");
    assert_eq!(b.intencao(&did("n1")).unwrap(), None);
    // saída total preenchida: o convertido volta
    saida(&mut b, "s", "cs", "2");
    b.registrar_fill(&venda("cs", "s1", "2")).unwrap();
    assert_eq!(res(&b, "a").devolvido, d("60"));
    assert_eq!(res(&b, "a").comprometido(), Decimal::ZERO);
    assert_eq!(reservado(&b).reservado, Decimal::ZERO);
    assert!(cabe(&mut b, "n1", "cn1", "60", "100"));
}

#[test]
fn saida_parcial_devolve_na_proporcao_da_quantidade() {
    // 60 (2 BTC) + 40 (1 BTC) = 100; sair de 1 BTC fecha metade da primeira: volta 30.
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    posicao(&mut b, "b", "cb", "1", "40");
    assert_eq!(reservado(&b).reservado, d("100"));
    saida(&mut b, "s", "cs", "1");
    b.registrar_fill(&venda("cs", "s1", "1")).unwrap();
    assert_eq!(res(&b, "a").devolvido, d("30"));
    assert_eq!(
        res(&b, "b").devolvido,
        Decimal::ZERO,
        "a mais antiga primeiro"
    );
    assert!(!cabe(&mut b, "n1", "cn1", "30.00000001", "100"));
    assert!(cabe(&mut b, "n1", "cn1", "30", "100"));
}

#[test]
fn saida_atravessa_entradas_e_o_excesso_nao_conta() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    posicao(&mut b, "b", "cb", "1", "40");
    saida(&mut b, "s", "cs", "3.5");
    // 2,5: fecha a primeira inteira (60) e metade da segunda (20)
    b.registrar_fill(&venda("cs", "s1", "2.5")).unwrap();
    assert_eq!(
        (res(&b, "a").devolvido, res(&b, "b").devolvido),
        (d("60"), d("20"))
    );
    assert_eq!(reservado(&b).reservado, d("20"));
    // mais 1, mas só 0,5 está aberto: devolve os 20 restantes e o excesso some
    b.registrar_fill(&venda("cs", "s2", "1")).unwrap();
    assert_eq!(
        (res(&b, "a").devolvido, res(&b, "b").devolvido),
        (d("60"), d("40"))
    );
    assert_eq!(reservado(&b).reservado, Decimal::ZERO);
    // e a devolução nunca passa do convertido
    for dd in ["a", "b"] {
        assert!(res(&b, dd).devolvido <= res(&b, dd).convertido);
    }
}

#[test]
fn so_saida_do_robo_no_lado_oposto_e_na_mesma_conta_devolve() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    // venda sem intenção do robô (manual): o orçamento continua comprometido
    b.registrar_fill(&venda("manual", "m1", "2")).unwrap();
    // saída de outra conta
    let mut n = nova("s1", "cs1");
    n.conta = "outra".into();
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    let mut f = venda("cs1", "o1", "2");
    f.conta = "outra".into();
    b.registrar_fill(&f).unwrap();
    // saída de futuros no mesmo símbolo
    let mut n = nova("s2", "cs2");
    n.mercado = Mercado::Futuros;
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    let mut f = venda("cs2", "fu1", "2");
    f.mercado = Mercado::Futuros;
    b.registrar_fill(&f).unwrap();
    // "saída" do mesmo lado da entrada (compra) não fecha a compra
    let mut n = nova("s3", "cs3");
    n.qtd = d("2");
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    b.registrar_fill(&fill_de("cs3", "c1", "2")).unwrap();
    assert_eq!(res(&b, "a").devolvido, Decimal::ZERO);
    assert_eq!(reservado(&b).reservado, d("60"));
}

#[test]
fn saida_antes_de_a_entrada_terminar_devolve_so_o_executado() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de(&mut b, "a", "ca", "2", "60");
    aberta(&mut b, "a");
    b.registrar_fill(&fill_de("ca", "e1", "0.5")).unwrap(); // converte 15
    saida(&mut b, "s", "cs", "2");
    b.registrar_fill(&venda("cs", "s1", "2")).unwrap(); // só 0,5 aberto
    let r = res(&b, "a");
    assert_eq!((r.convertido, r.devolvido), (d("15"), d("15")));
    assert_eq!(
        reservado(&b).reservado,
        d("45"),
        "os 45 ainda esperam execução"
    );
    b.registrar_fill(&fill_de("ca", "e2", "1.5")).unwrap();
    assert_eq!(res(&b, "a").comprometido(), d("45"), "e agora são posição");
}

#[test]
fn banco_na_versao_3_sobe_e_marca_as_entradas_pelas_reservas() {
    let p = Pasta::nova();
    {
        let mut c = Connection::open(p.banco()).unwrap();
        assert_eq!(migracoes::migrar_ate(&mut c, 3).unwrap(), 3);
        c.execute_batch(
            "INSERT INTO intencoes (decision_id, venue, ambiente, conta, mercado, simbolo, lado,
                 tipo, disparo, qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo,
                 estado, criada_em, atualizada_em)
             VALUES ('a', 'binance', 'demo', 'principal', 'spot', 'BTC/USDT', 'compra',
                 'mercado', NULL, '2', 0, 'risco-v1', 'client_order_id', 'ca',
                 'PREENCHIDA', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                    ('s', 'binance', 'demo', 'principal', 'spot', 'BTC/USDT', 'venda',
                 'mercado', NULL, '2', 0, 'risco-v1', 'client_order_id', 'cs',
                 'ABERTA', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
             INSERT INTO reservas (intencao_id, venue, ambiente, conta, ativo, valor, liberado,
                 convertido, estado, criada_em, atualizada_em)
             VALUES (1, 'binance', 'demo', 'principal', 'USDT', '20', '0', '20', 'CONVERTIDA',
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.versao_esquema().unwrap(), migracoes::ultima_versao());
    assert_eq!(reservado(&b).reservado, d("20"));
    b.registrar_fill(&venda("cs", "s1", "2")).unwrap();
    assert_eq!(res(&b, "a").devolvido, d("20"));
    assert_eq!(reservado(&b).reservado, Decimal::ZERO);
}

// --- base da perda diária (R5.D4, SPEC-002 P8) -----------------------------------------------

fn base(b: &mut Banco, conta: &str, quando: DateTime<Utc>, capital: &str) -> BaseDia {
    b.base_do_dia("binance", Ambiente::Demo, conta, quando, d(capital))
        .unwrap()
}

#[test]
fn base_do_dia_grava_uma_vez_e_sobrevive_ao_reinicio() {
    let p = Pasta::nova();
    let dia = |seg| t(seg).date_naive();
    let esperada = |seg, cap: &str| BaseDia {
        dia: dia(seg),
        capital_inicio: d(cap),
    };
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        assert_eq!(base(&mut b, "principal", t(0), "1000"), esperada(0, "1000"));
        // mesmo dia, capital menor: a base fica
        assert_eq!(base(&mut b, "principal", t(60), "940"), esperada(0, "1000"));
    }
    // reinício no mesmo dia: nova conexão, a base gravada continua
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(
        base(&mut b, "principal", t(120), "940"),
        esperada(0, "1000")
    );
    // outra conta tem a própria base
    assert_eq!(base(&mut b, "outra", t(120), "50"), esperada(0, "50"));
    // virada do dia UTC: nova base
    assert_eq!(
        base(&mut b, "principal", t(86_400), "940"),
        esperada(86_400, "940")
    );
    // relógio voltando para o dia anterior: mantém a do dia mais recente
    assert_eq!(
        base(&mut b, "principal", t(60), "2000"),
        esperada(86_400, "940")
    );
}

#[test]
fn base_do_dia_e_imutavel_e_recusa_dado_invalido() {
    let p = Pasta::nova();
    let mut b = Banco::abrir(&p.banco()).unwrap();
    base(&mut b, "principal", t(0), "1000");
    for (venue, conta, cap) in [
        ("", "c", "1"),
        ("binance", " ", "1"),
        ("binance", "c", "-1"),
    ] {
        assert!(matches!(
            b.base_do_dia(venue, Ambiente::Demo, conta, t(0), d(cap)),
            Err(ErroArmazenamento::Invalida(_))
        ));
    }
    drop(b);
    let c = Connection::open(p.banco()).unwrap();
    for sql in [
        "UPDATE dias_risco SET capital_inicio = '9999'",
        "DELETE FROM dias_risco",
    ] {
        let e = c.execute(sql, []).unwrap_err().to_string();
        assert!(e.contains("base do dia"), "{sql}: {e}");
    }
}

// --- isolamento por símbolo e ambiente (R5.D5) -----------------------------------------------

#[test]
fn saida_em_outro_simbolo_nao_devolve() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60"); // BTC/USDT
    let eth = Simbolo::novo("ETH", "USDT").unwrap();
    let mut n = nova("s", "cs");
    n.simbolo = eth.clone();
    n.qtd = d("2");
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    aberta(&mut b, "s");
    let mut f = venda("cs", "e1", "2");
    f.simbolo = eth;
    assert!(b.registrar_fill(&f).unwrap());
    assert_eq!(res(&b, "a").devolvido, Decimal::ZERO);
    assert_eq!(
        reservado(&b).reservado,
        d("60"),
        "BTC segue com 60 comprometidos"
    );
}

#[test]
fn saida_em_outro_ambiente_nao_devolve() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60"); // demo
    let mut n = nova("s", "cs");
    n.ambiente = Ambiente::Producao;
    n.qtd = d("2");
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
    aberta(&mut b, "s");
    let mut f = venda("cs", "p1", "2");
    f.ambiente = Ambiente::Producao;
    assert!(b.registrar_fill(&f).unwrap());
    assert_eq!(res(&b, "a").devolvido, Decimal::ZERO);
    assert_eq!(
        reservado(&b).reservado,
        d("60"),
        "a demo segue com 60 comprometidos"
    );
}

#[test]
fn base_do_dia_de_um_ambiente_nao_vale_para_o_outro() {
    let mut b = Banco::em_memoria().unwrap();
    let base_em = |b: &mut Banco, amb, capital: &str| {
        b.base_do_dia("binance", amb, "principal", t(0), d(capital))
            .unwrap()
            .capital_inicio
    };
    assert_eq!(base_em(&mut b, Ambiente::Demo, "1000"), d("1000"));
    assert_eq!(
        base_em(&mut b, Ambiente::Producao, "500"),
        d("500"),
        "produção grava a própria base"
    );
    assert_eq!(base_em(&mut b, Ambiente::Demo, "1"), d("1000"));
    assert_eq!(base_em(&mut b, Ambiente::Producao, "1"), d("500"));
}

// --- R7.D1: proteção, posições e descarte (R17) -----------------------------------------------

fn protecao(stop: &str, alvo: Option<&str>) -> Protecao {
    Protecao {
        stop: d(stop),
        alvo: alvo.map(d),
    }
}

fn entrada_protegida(b: &mut Banco, dd: &str, cid: &str, p: &Protecao) {
    let mut n = nova(dd, cid);
    n.qtd = d("2");
    b.inserir_entrada_protegida(
        "binance",
        &Intencao::nova(n).unwrap(),
        &reserva("20"),
        p,
        |_| Ok::<(), String>(()),
    )
    .unwrap()
    .unwrap();
}

fn posicoes(b: &Banco) -> Vec<PosicaoAberta> {
    b.posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap()
}

#[test]
fn descarte_de_preparada_libera_a_reserva_e_grava_o_motivo() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    assert!(
        b.descartar_preparada(&did("d1"), "candle velho", t(10))
            .unwrap()
    );
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Cancelada);
    assert_eq!(res(&b, "d1"), reserva_esperada("20", "0", "LIBERADA"));
    assert_eq!(
        b.descarte(&did("d1")).unwrap(),
        Some(("candle velho".to_owned(), t(10)))
    );
    // de novo: nada muda
    assert!(!b.descartar_preparada(&did("d1"), "outra", t(11)).unwrap());
    assert_eq!(b.descarte(&did("d1")).unwrap().unwrap().0, "candle velho");

    // depois de EM_ENVIO, nunca
    entrada_de_2(&mut b, "d2", "c2");
    entrada_de_2(&mut b, "d3", "c3");
    b.iniciar_envio(&did("d2"), t(1)).unwrap();
    assert!(!b.descartar_preparada(&did("d2"), "velha", t(10)).unwrap());
    assert_eq!(estado(&b, "d2"), EstadoOrdem::EmEnvio);
    assert_eq!(b.descarte(&did("d2")).unwrap(), None);
    assert_eq!(res(&b, "d2").estado, "ATIVA");

    // sem motivo, ou intenção que não existe
    assert!(matches!(
        b.descartar_preparada(&did("d3"), "  ", t(10)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert!(matches!(
        b.descartar_preparada(&did("nao-existe"), "x", t(10)),
        Err(ErroArmazenamento::NaoEncontrada(_))
    ));
    assert_eq!(estado(&b, "d3"), EstadoOrdem::Preparada);
}

#[test]
fn preparada_so_vai_a_cancelada_pelo_descarte() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_de_2(&mut b, "d1", "c1");
    assert!(matches!(
        b.transicionar(&did("d1"), EstadoOrdem::Cancelada, t(10)),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert_eq!(estado(&b, "d1"), EstadoOrdem::Preparada);
    assert_eq!(b.descarte(&did("d1")).unwrap(), None);
}

#[test]
fn descarte_e_protecao_nao_mudam_nem_somem() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", Some("12")));
    entrada_de_2(&mut b, "d2", "c2");
    b.descartar_preparada(&did("d2"), "velha", t(10)).unwrap();
    for sql in [
        "UPDATE protecoes SET stop = '1'",
        "DELETE FROM protecoes",
        "UPDATE descartes SET motivo = 'x'",
        "DELETE FROM descartes",
    ] {
        assert!(b.conn.execute(sql, []).is_err(), "{sql}");
    }
    assert_eq!(
        b.protecao(&did("d1")).unwrap(),
        Some(protecao("9", Some("12")))
    );
}

#[test]
fn entrada_protegida_grava_stop_e_alvo_na_mesma_transacao() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", None));
    assert_eq!(b.protecao(&did("d1")).unwrap(), Some(protecao("9", None)));
    assert_eq!(res(&b, "d1").valor, d("20"));

    // recusa do risco: nem intenção, nem reserva, nem proteção
    let mut n = nova("d2", "c2");
    n.qtd = d("2");
    let r = b
        .inserir_entrada_protegida(
            "binance",
            &Intencao::nova(n).unwrap(),
            &reserva("20"),
            &protecao("9", None),
            |_| Err("não cabe"),
        )
        .unwrap();
    assert_eq!(r, Err("não cabe"));
    assert!(b.intencao(&did("d2")).unwrap().is_none());
    assert_eq!(b.protecao(&did("d2")).unwrap(), None);

    // stop ou alvo que não são positivos
    for p in [protecao("0", None), protecao("9", Some("-1"))] {
        let i = Intencao::nova(nova("d3", "c3")).unwrap();
        assert!(matches!(
            b.inserir_entrada_protegida(
                "binance",
                &i,
                &reserva("20"),
                &p,
                |_| Ok::<(), String>(())
            ),
            Err(ErroArmazenamento::Invalida(_))
        ));
    }
    assert!(b.intencao(&did("d3")).unwrap().is_none());
    // entrada sem proteção (caminho antigo) não tem proteção gravada
    entrada_de_2(&mut b, "d4", "c4");
    assert_eq!(b.protecao(&did("d4")).unwrap(), None);
}

/// Saída do robô (venda, `entrada = 0`) gravada, para os fills dela contarem na posição.
fn saida_gravada(b: &mut Banco, dd: &str, cid: &str) {
    let mut n = nova(dd, cid);
    n.lado = LadoOrdem::Venda;
    b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
        .unwrap();
}

#[test]
fn posicao_vem_dos_fills_com_a_protecao_da_entrada() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", Some("12")));
    assert!(posicoes(&b).is_empty(), "sem fill não há posição");
    aberta(&mut b, "d1");
    let mut f1 = fill_de("c1", "n1", "1.5");
    f1.comissao = d("0.0015");
    f1.ativo_comissao = "BTC".into();
    let f2 = Fill {
        preco: d("12"),
        em: t(7),
        ..fill_de("c1", "n2", "0.5")
    };
    b.registrar_fill(&f1).unwrap();
    b.registrar_fill(&f2).unwrap();
    // fill de outra conta, ambiente ou venue não conta
    for f in [
        Fill {
            conta: "outra".into(),
            ..fill_de("c1", "n3", "5")
        },
        Fill {
            ambiente: Ambiente::Producao,
            ..fill_de("c1", "n4", "5")
        },
        Fill {
            venue: "paper".into(),
            ..fill_de("c1", "n5", "5")
        },
    ] {
        b.registrar_fill(&f).unwrap();
    }
    let p = posicoes(&b);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].simbolo, btc());
    assert_eq!(p[0].qtd, d("1.9985"), "2 comprados − 0.0015 de taxa em BTC");
    assert_eq!(p[0].entrada, d("10.5"), "(1.5 × 10 + 0.5 × 12) / 2");
    assert_eq!(p[0].aberta_em, t(5));
    assert_eq!(p[0].decision_id_entrada, did("d1"));
    assert_eq!(p[0].protecao, Some(protecao("9", Some("12"))));

    // a venda de tudo, pela saída do robô, fecha a posição
    saida_gravada(&mut b, "d9", "c9");
    let venda = Fill {
        client_order_id: ClientOrderId::novo("c9").unwrap(),
        ..fill("n6", LadoOrdem::Venda, "1.9985", "11")
    };
    b.registrar_fill(&venda).unwrap();
    assert!(posicoes(&b).is_empty());
}

#[test]
fn posicao_usa_a_entrada_mais_recente_com_fill() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", None));
    aberta(&mut b, "d1");
    b.registrar_fill(&fill_de("c1", "n1", "2")).unwrap();
    saida_gravada(&mut b, "d8", "c8");
    b.registrar_fill(&Fill {
        client_order_id: ClientOrderId::novo("c8").unwrap(),
        ..fill("n2", LadoOrdem::Venda, "2", "11")
    })
    .unwrap();
    // segunda entrada, com fill; uma terceira sem fill não muda nada
    entrada_protegida(&mut b, "d2", "c2", &protecao("18", Some("25")));
    aberta(&mut b, "d2");
    b.registrar_fill(&Fill {
        preco: d("20"),
        ..fill_de("c2", "n3", "1")
    })
    .unwrap();
    entrada_protegida(&mut b, "d3", "c3", &protecao("1", None));
    let p = posicoes(&b);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].qtd, d("1"));
    assert_eq!(p[0].entrada, d("20"));
    assert_eq!(p[0].decision_id_entrada, did("d2"));
    assert_eq!(p[0].protecao, Some(protecao("18", Some("25"))));
}

#[test]
fn fill_sem_entrada_do_robo_nao_vira_posicao() {
    let mut b = Banco::em_memoria().unwrap();
    // compra de uma intenção que não é entrada (ex.: recompra manual registrada)
    b.inserir_intencao("binance", &intencao("d1", "c1"), None)
        .unwrap();
    b.registrar_fill(&fill_de("c1", "n1", "1")).unwrap();
    assert!(posicoes(&b).is_empty());
    // entrada antiga, sem proteção: posição aparece sem stop
    entrada_de_2(&mut b, "d2", "c2");
    aberta(&mut b, "d2");
    b.registrar_fill(&fill_de("c2", "n2", "2")).unwrap();
    let p = posicoes(&b);
    assert_eq!(p.len(), 1);
    assert_eq!(
        p[0].qtd,
        d("3"),
        "a quantidade soma todos os fills do símbolo"
    );
    assert_eq!(p[0].protecao, None);
}

#[test]
fn chave_do_fill_e_conta_simbolo_e_id_do_negocio() {
    let mut b = Banco::em_memoria().unwrap();
    let f = fill("701", LadoOrdem::Compra, "1", "10");
    assert!(b.registrar_fill(&f).unwrap());
    // ids de negócio não são globais: o mesmo número em outro símbolo é outro negócio
    let eth = Fill {
        simbolo: Simbolo::novo("ETH", "USDT").unwrap(),
        ..f.clone()
    };
    assert!(b.registrar_fill(&eth).unwrap());
    // repetido, mesmo com outros valores (resposta e consulta divergentes), não soma de novo
    let outro_valor = Fill {
        qtd: d("5"),
        preco: d("11"),
        ..f.clone()
    };
    assert!(!b.registrar_fill(&outro_valor).unwrap());
    assert_eq!(b.total_fills().unwrap(), 2);
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "BTC")
            .unwrap(),
        d("1")
    );
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "USDT")
            .unwrap(),
        d("-20")
    );
}

// --- importação do Python e negócios manuais (R7.D4) ------------------------------------------

#[test]
fn negocio_manual_nao_entra_na_posicao() {
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", None));
    aberta(&mut b, "d1");
    b.registrar_fill(&fill_de("c1", "n1", "1")).unwrap();
    // histórico manual da conta, trazido pela primeira leitura dos negócios do símbolo
    b.registrar_fill(&fill_de("web_manual1", "n2", "5"))
        .unwrap();
    b.registrar_fill(&venda("web_manual2", "n3", "0.3"))
        .unwrap();
    let p = posicoes(&b);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].qtd, d("1"), "só o que o robô comprou");
    // manual sozinho, sem entrada do robô, também não vira posição
    let mut b = Banco::em_memoria().unwrap();
    b.registrar_fill(&fill_de("web_manual1", "n2", "5"))
        .unwrap();
    assert!(posicoes(&b).is_empty());
}

fn sha(c: char) -> String {
    std::iter::repeat_n(c, 64).collect()
}

fn importacao(posicoes: Vec<PosicaoImportada>) -> Importacao {
    Importacao {
        venue: "binance".into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        arquivo: "demo_spot.json".into(),
        sha256: sha('a'),
        posicoes,
        caixa: None,
        base_do_dia: None,
        em: t(100),
    }
}

fn importada(
    base: &str,
    qtd: &str,
    entrada: &str,
    stop: &str,
    alvo: Option<&str>,
) -> PosicaoImportada {
    PosicaoImportada {
        simbolo: Simbolo::novo(base, "USDT").unwrap(),
        qtd: d(qtd),
        entrada: d(entrada),
        protecao: protecao(stop, alvo),
        aberta_em: t(10),
    }
}

#[test]
fn importacao_vira_posicao_protegida_que_ocupa_orcamento() {
    let mut b = Banco::em_memoria().unwrap();
    let mut imp = importacao(vec![
        importada("BTC", "0.5", "100", "90", Some("120")),
        importada("ETH", "2", "30", "27", None),
    ]);
    imp.base_do_dia = Some((t(100).date_naive(), d("1000")));
    assert_eq!(
        b.importar_posicoes(&imp).unwrap(),
        ResultadoImportacao::Importada { posicoes: 2 }
    );
    let p = posicoes(&b);
    assert_eq!(p.len(), 2);
    let pb = p.iter().find(|x| x.simbolo == btc()).unwrap();
    assert_eq!(
        (pb.qtd, pb.entrada, pb.aberta_em),
        (d("0.5"), d("100"), t(10))
    );
    assert_eq!(pb.protecao, Some(protecao("90", Some("120"))));
    let eth = p.iter().find(|x| x.simbolo.base() == "ETH").unwrap();
    assert_eq!(eth.protecao, Some(protecao("27", None)));
    // a intenção importada é uma entrada terminada, nunca enviada
    let i = b.intencao(&pb.decision_id_entrada).unwrap().unwrap();
    assert_eq!(i.intencao.estado(), EstadoOrdem::Preenchida);
    assert!(i.intencao.client_order_id().como_str().starts_with("imp-"));
    assert_eq!(b.total_tentativas_envio().unwrap(), 0);
    // 0.5 × 100 + 2 × 30 comprometidos no orçamento de USDT
    assert_eq!(reservado(&b).reservado, d("110"));
    assert_eq!(reservado(&b).reservas_ativas, 0);
    // na corretora o saldo é o da conta: nada no razão
    assert!(b.lancamentos().unwrap().is_empty());
    // base do dia do Python vale para hoje
    let base = b
        .base_do_dia("binance", Ambiente::Demo, "principal", t(200), d("1"))
        .unwrap();
    assert_eq!(base.capital_inicio, d("1000"));

    // a venda do robô fecha a posição e devolve o orçamento
    saida_gravada(&mut b, "s1", "cs1");
    b.registrar_fill(&Fill {
        simbolo: btc(),
        ..venda("cs1", "v1", "0.5")
    })
    .unwrap();
    assert_eq!(posicoes(&b).len(), 1);
    assert_eq!(reservado(&b).reservado, d("60"));
}

#[test]
fn importacao_e_uma_vez_e_tudo_ou_nada() {
    let mut b = Banco::em_memoria().unwrap();
    let imp = importacao(vec![importada("BTC", "0.5", "100", "90", None)]);
    b.importar_posicoes(&imp).unwrap();
    // o mesmo arquivo de novo: nada muda
    assert!(matches!(
        b.importar_posicoes(&imp).unwrap(),
        ResultadoImportacao::JaImportada { em } if em == t(100)
    ));
    // mesmo nome, outro conteúdo: nada muda, e o chamador fica sabendo
    let mudou = Importacao {
        sha256: sha('b'),
        posicoes: vec![importada("BTC", "0.7", "100", "90", None)],
        ..imp.clone()
    };
    assert!(matches!(
        b.importar_posicoes(&mudou).unwrap(),
        ResultadoImportacao::ArquivoMudou { .. }
    ));
    assert_eq!(posicoes(&b)[0].qtd, d("0.5"));
    // outra conta é outra importação
    let outra = Importacao {
        conta: "outra".into(),
        ..imp.clone()
    };
    assert_eq!(
        b.importar_posicoes(&outra).unwrap(),
        ResultadoImportacao::Importada { posicoes: 1 }
    );

    // o robô já operou um dos símbolos: recusa tudo, sem gravar nada
    let mut b = Banco::em_memoria().unwrap();
    entrada_protegida(&mut b, "d1", "c1", &protecao("9", None));
    let conflito = importacao(vec![
        importada("ETH", "2", "30", "27", None),
        importada("BTC", "0.5", "100", "90", None),
    ]);
    let e = b.importar_posicoes(&conflito).unwrap_err();
    assert!(
        matches!(&e, ErroArmazenamento::ImportacaoRecusada(m) if m.contains("BTC")),
        "{e}"
    );
    let n: i64 = b
        .conexao()
        .query_row("SELECT count(*) FROM importacoes", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(b.total_fills().unwrap(), 0);

    // dados inválidos: recusa antes de gravar
    let mut b = Banco::em_memoria().unwrap();
    for ruim in [
        importacao(vec![importada("BTC", "0", "100", "90", None)]),
        importacao(vec![importada("BTC", "1", "0", "90", None)]),
        importacao(vec![importada("BTC", "1", "100", "0", None)]),
        importacao(vec![importada("BTC", "1", "100", "90", Some("0"))]),
        importacao(vec![
            importada("BTC", "1", "100", "90", None),
            importada("BTC", "2", "100", "90", None),
        ]),
        Importacao {
            sha256: "xyz".into(),
            ..importacao(vec![])
        },
        Importacao {
            arquivo: " ".into(),
            ..importacao(vec![])
        },
        Importacao {
            base_do_dia: Some((t(0).date_naive(), d("-1"))),
            ..importacao(vec![])
        },
    ] {
        assert!(matches!(
            b.importar_posicoes(&ruim),
            Err(ErroArmazenamento::ImportacaoRecusada(_))
        ));
    }
    assert!(posicoes(&b).is_empty());
    assert_eq!(b.total_fills().unwrap(), 0);
}

#[test]
fn importacao_do_paper_lanca_posicao_e_caixa_no_razao() {
    let mut b = Banco::em_memoria().unwrap();
    let imp = Importacao {
        venue: "paper".into(),
        caixa: Some(CaixaImportado {
            ativo: "USDT".into(),
            ajuste: d("-12.5"),
        }),
        ..importacao(vec![importada("BTC", "0.5", "100", "90", None)])
    };
    b.importar_posicoes(&imp).unwrap();
    let mut l: Vec<(String, String, Decimal)> = b
        .lancamentos()
        .unwrap()
        .into_iter()
        .map(|l| (l.ativo, l.motivo, l.valor))
        .collect();
    l.sort();
    assert_eq!(
        l,
        vec![
            ("BTC".into(), "ajuste".into(), d("0.5")),
            ("USDT".into(), "ajuste".into(), d("-50.0")),
            ("USDT".into(), "ajuste".into(), d("-12.5")),
        ]
    );
    // caixa sem ajuste não grava lançamento de caixa
    let mut b = Banco::em_memoria().unwrap();
    let imp = Importacao {
        caixa: Some(CaixaImportado {
            ativo: "USDT".into(),
            ajuste: d("0"),
        }),
        ..importacao(vec![])
    };
    b.importar_posicoes(&imp).unwrap();
    assert!(b.lancamentos().unwrap().is_empty());
}

#[test]
fn base_do_dia_ja_gravada_nao_e_trocada_pela_importacao() {
    let mut b = Banco::em_memoria().unwrap();
    b.base_do_dia("binance", Ambiente::Demo, "principal", t(50), d("800"))
        .unwrap();
    let imp = Importacao {
        base_do_dia: Some((t(50).date_naive(), d("1000"))),
        ..importacao(vec![])
    };
    b.importar_posicoes(&imp).unwrap();
    let base = b
        .base_do_dia("binance", Ambiente::Demo, "principal", t(60), d("1"))
        .unwrap();
    assert_eq!(base.capital_inicio, d("800"));
}

#[test]
fn importacao_e_imutavel() {
    let mut b = Banco::em_memoria().unwrap();
    b.importar_posicoes(&importacao(vec![importada(
        "BTC", "0.5", "100", "90", None,
    )]))
    .unwrap();
    for sql in [
        "UPDATE importacoes SET sha256 = 'x'",
        "DELETE FROM importacoes",
        "UPDATE intencoes_importadas SET importacao_id = 9",
        "DELETE FROM intencoes_importadas",
    ] {
        assert!(b.conexao().execute(sql, []).is_err(), "{sql}");
    }
}

// --- negócio repetido com valores diferentes (R7b.D1) ---------------------------------------

#[test]
fn negocio_repetido_com_outros_valores_vira_alerta_e_o_gravado_vale() {
    let mut b = Banco::em_memoria().unwrap();
    let f = fill("701", LadoOrdem::Compra, "1", "10");
    assert!(b.registrar_fill(&f).unwrap());
    // repetido igual, ou igual como número: nada
    assert!(!b.registrar_fill(&f).unwrap());
    let mesmo_numero = Fill {
        qtd: d("1.000"),
        preco: d("10.0"),
        ..f.clone()
    };
    assert!(!b.registrar_fill(&mesmo_numero).unwrap());
    assert_eq!(b.total_divergencias_fill().unwrap(), 0);

    // outra quantidade: o gravado vale, e o alerta fica uma vez por versão recebida
    let outra = Fill {
        qtd: d("1.5"),
        ..f.clone()
    };
    assert!(!b.registrar_fill(&outra).unwrap());
    assert!(!b.registrar_fill(&outra).unwrap());
    let outra_ordem = Fill {
        client_order_id: ClientOrderId::novo("c-outra").unwrap(),
        ..f.clone()
    };
    assert!(!b.registrar_fill(&outra_ordem).unwrap());
    assert_eq!(b.total_divergencias_fill().unwrap(), 2);
    let v = b.divergencias_fill_desde(0).unwrap();
    assert_eq!(v[0].id_negocio, "701");
    assert_eq!(v[0].simbolo, btc());
    assert_eq!(v[0].gravado.qtd, d("1"));
    assert_eq!(v[0].recebido.qtd, d("1.5"));
    assert_eq!(v[1].recebido.client_order_id, "c-outra");
    assert_eq!(b.divergencias_fill_desde(1).unwrap().len(), 1);
    assert_eq!(b.total_fills().unwrap(), 1);
    // o razão e a posição continuam com o primeiro
    let soma: Decimal = b
        .lancamentos()
        .unwrap()
        .iter()
        .filter(|l| l.ativo == "BTC")
        .map(|l| l.valor)
        .sum();
    assert_eq!(soma, d("1"));
    // comissão, preço e lado também contam
    for g in [
        Fill {
            comissao: d("0.5"),
            ..f.clone()
        },
        Fill {
            preco: d("11"),
            ..f.clone()
        },
        Fill {
            lado: LadoOrdem::Venda,
            ..f.clone()
        },
        Fill {
            ativo_comissao: "BNB".into(),
            ..f.clone()
        },
    ] {
        let antes = b.total_divergencias_fill().unwrap();
        b.registrar_fill(&g).unwrap();
        assert_eq!(b.total_divergencias_fill().unwrap(), antes + 1, "{g:?}");
    }
    for sql in [
        "UPDATE divergencias_fill SET qtd = '9'",
        "DELETE FROM divergencias_fill",
    ] {
        assert!(b.conexao().execute(sql, []).is_err(), "{sql}");
    }
}

// --- liberação de venda manual (R7b.D2) ------------------------------------------------------

fn manual(id_negocio: &str, qtd: &str, em: i64) -> Fill {
    Fill {
        em: t(em),
        ..venda("web_manual", id_negocio, qtd)
    }
}

fn pedido_lib(qtd: &str) -> PedidoLiberacao {
    PedidoLiberacao {
        venue: "binance".into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        qtd: d(qtd),
        autor: "bruno".into(),
        motivo: "vendi 0,5 no app".into(),
    }
}

fn livres(b: &Banco) -> Vec<(String, Decimal)> {
    b.vendas_manuais_livres(
        "binance",
        Ambiente::Demo,
        "principal",
        Mercado::Spot,
        &btc(),
    )
    .unwrap()
    .into_iter()
    .map(|v| (v.id_negocio, v.livre))
    .collect()
}

fn liberacoes(b: &Banco) -> Vec<Liberacao> {
    b.liberacoes("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap()
}

#[test]
fn liberar_venda_manual_tira_da_posicao_e_devolve_o_orcamento() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    b.registrar_fill(&manual("m1", "0.5", 10)).unwrap();
    assert_eq!(
        posicoes(&b)[0].qtd,
        d("2"),
        "venda manual não muda a posição"
    );
    assert_eq!(livres(&b), vec![("m1".to_owned(), d("0.5"))]);

    let l = b.liberar_venda_manual(&pedido_lib("0.5"), t(20)).unwrap();
    assert_eq!(l.qtd, d("0.5"));
    assert_eq!(l.orcamento_devolvido, d("15"), "60 × 0,5 / 2");
    assert_eq!(l.provas, vec![("m1".to_owned(), d("0.5"))]);
    assert_eq!(liberacoes(&b), vec![l]);
    assert_eq!(posicoes(&b)[0].qtd, d("1.5"));
    assert_eq!(res(&b, "a").devolvido, d("15"));
    assert_eq!(reservado(&b).reservado, d("45"));
    assert_eq!(livres(&b), vec![("m1".to_owned(), Decimal::ZERO)]);

    // a mesma venda não prova duas liberações
    assert!(matches!(
        b.liberar_venda_manual(&pedido_lib("0.1"), t(21)),
        Err(ErroArmazenamento::LiberacaoRecusada(_))
    ));
    assert_eq!(liberacoes(&b).len(), 1);

    // o robô vende o resto: a posição fecha e o orçamento volta inteiro
    saida(&mut b, "s", "cs", "1.5");
    b.registrar_fill(&venda("cs", "s1", "1.5")).unwrap();
    assert!(posicoes(&b).is_empty());
    assert_eq!(res(&b, "a").devolvido, d("60"));
    assert_eq!(reservado(&b).reservado, Decimal::ZERO);
    // a liberação antiga não tira nada de uma posição nova
    posicao(&mut b, "a2", "ca2", "1", "30");
    assert_eq!(posicoes(&b)[0].qtd, d("1"));
}

#[test]
fn liberacao_usa_as_vendas_mais_antigas_primeiro() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    b.registrar_fill(&manual("m1", "0.3", 10)).unwrap();
    b.registrar_fill(&manual("m2", "0.4", 11)).unwrap();
    let l = b.liberar_venda_manual(&pedido_lib("0.5"), t(20)).unwrap();
    assert_eq!(
        l.provas,
        vec![("m1".to_owned(), d("0.3")), ("m2".to_owned(), d("0.2"))]
    );
    assert_eq!(
        livres(&b),
        vec![("m1".to_owned(), d("0")), ("m2".to_owned(), d("0.2"))]
    );
    let l = b.liberar_venda_manual(&pedido_lib("0.2"), t(21)).unwrap();
    assert_eq!(l.provas, vec![("m2".to_owned(), d("0.2"))]);
    assert_eq!(posicoes(&b)[0].qtd, d("1.3"));
    assert_eq!(liberacoes(&b).len(), 2);
}

#[test]
fn liberacao_recusada_nao_grava_nada() {
    let recusada = |b: &mut Banco, p: &PedidoLiberacao| {
        let r = b.liberar_venda_manual(p, t(20));
        assert!(
            matches!(r, Err(ErroArmazenamento::LiberacaoRecusada(_))),
            "{p:?}: {r:?}"
        );
        assert!(liberacoes(b).is_empty());
    };
    let mut b = Banco::em_memoria().unwrap();
    b.registrar_fill(&manual("m0", "1", 10)).unwrap();
    // sem posição do robô
    recusada(&mut b, &pedido_lib("0.5"));
    assert!(livres(&b).is_empty());

    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    // venda manual antes da posição abrir (o histórico da conta), compra manual, venda do
    // robô e venda de outra conta, ambiente ou mercado não provam nada
    b.registrar_fill(&manual("antes", "1", 1)).unwrap();
    b.registrar_fill(&Fill {
        lado: LadoOrdem::Compra,
        ..manual("compra", "1", 10)
    })
    .unwrap();
    b.registrar_fill(&Fill {
        conta: "outra".into(),
        ..manual("outra-conta", "1", 10)
    })
    .unwrap();
    b.registrar_fill(&Fill {
        ambiente: Ambiente::Producao,
        ..manual("outro-ambiente", "1", 10)
    })
    .unwrap();
    b.registrar_fill(&Fill {
        mercado: Mercado::Futuros,
        ..manual("outro-mercado", "1", 10)
    })
    .unwrap();
    assert!(livres(&b).is_empty(), "{:?}", livres(&b));
    recusada(&mut b, &pedido_lib("0.5"));

    b.registrar_fill(&manual("m1", "3", 10)).unwrap();
    let mut p = pedido_lib("0.5");
    p.autor = " ".into();
    recusada(&mut b, &p);
    let mut p = pedido_lib("0.5");
    p.motivo = String::new();
    recusada(&mut b, &p);
    recusada(&mut b, &pedido_lib("0"));
    recusada(&mut b, &pedido_lib("-1"));
    let mut p = pedido_lib("0.5");
    p.mercado = Mercado::Futuros;
    recusada(&mut b, &p);
    assert!(
        matches!(b.liberar_venda_manual(&p, t(20)), Err(ErroArmazenamento::LiberacaoRecusada(m)) if m.contains("só spot"))
    );
    // mais que a posição do robô (2), mesmo com 3 vendidos à mão
    recusada(&mut b, &pedido_lib("2.5"));
    // saída do robô sem desfecho no símbolo
    saida(&mut b, "s", "cs", "2");
    recusada(&mut b, &pedido_lib("0.5"));
    b.transicionar(&did("s"), EstadoOrdem::Cancelada, t(15))
        .unwrap();
    assert_eq!(posicoes(&b)[0].qtd, d("2"));
    assert_eq!(res(&b, "a").devolvido, Decimal::ZERO);
    // agora sim, e até a posição inteira
    let l = b.liberar_venda_manual(&pedido_lib("2"), t(20)).unwrap();
    assert_eq!(l.orcamento_devolvido, d("60"));
    assert!(posicoes(&b).is_empty());
}

#[test]
fn liberacao_e_suas_provas_sao_imutaveis() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    b.registrar_fill(&manual("m1", "0.5", 10)).unwrap();
    b.liberar_venda_manual(&pedido_lib("0.5"), t(20)).unwrap();
    for sql in [
        "UPDATE liberacoes SET qtd = '9'",
        "DELETE FROM liberacoes",
        "UPDATE liberacao_fills SET qtd = '9'",
        "DELETE FROM liberacao_fills",
        "INSERT INTO liberacoes (venue, ambiente, conta, mercado, simbolo, qtd,
             orcamento_devolvido, autor, motivo, criada_em)
         VALUES ('binance', 'demo', 'principal', 'spot', 'BTC/USDT', '1', '0', ' ', 'x', 'y')",
    ] {
        assert!(b.conexao().execute(sql, []).is_err(), "{sql}");
    }
    assert_eq!(liberacoes(&b).len(), 1);
}

#[test]
fn venda_do_robo_nao_prova_liberacao() {
    let mut b = Banco::em_memoria().unwrap();
    posicao(&mut b, "a", "ca", "2", "60");
    // saída parcial do robô de 0,5, preenchida: é do robô, não é venda manual
    saida(&mut b, "s", "cs", "0.5");
    b.registrar_fill(&Fill {
        em: t(10),
        ..venda("cs", "s1", "0.5")
    })
    .unwrap();
    b.transicionar(&did("s"), EstadoOrdem::Preenchida, t(11))
        .unwrap();
    assert_eq!(posicoes(&b)[0].qtd, d("1.5"));
    assert!(livres(&b).is_empty(), "{:?}", livres(&b));
    assert!(matches!(
        b.liberar_venda_manual(&pedido_lib("0.5"), t(20)),
        Err(ErroArmazenamento::LiberacaoRecusada(_))
    ));
    assert_eq!(posicoes(&b)[0].qtd, d("1.5"));
}

#[test]
fn liberacao_e_recusada_com_saida_do_robo_em_cada_estado_sem_desfecho() {
    // R7b.D3: nos seis estados a venda do robô pode executar (ou já ter executado sem que o
    // robô saiba); liberar aí tiraria a mesma quantidade duas vezes da posição.
    type Caminho = &'static [EstadoOrdem];
    let caminhos: [(EstadoOrdem, Caminho); 6] = [
        (EstadoOrdem::Preparada, &[]),
        (EstadoOrdem::EmEnvio, &[EstadoOrdem::EmEnvio]),
        (
            EstadoOrdem::Aberta,
            &[EstadoOrdem::EmEnvio, EstadoOrdem::Aberta],
        ),
        (
            EstadoOrdem::Parcial,
            &[
                EstadoOrdem::EmEnvio,
                EstadoOrdem::Aberta,
                EstadoOrdem::Parcial,
            ],
        ),
        (
            EstadoOrdem::Incerta,
            &[EstadoOrdem::EmEnvio, EstadoOrdem::Incerta],
        ),
        (
            EstadoOrdem::EmConciliacao,
            &[
                EstadoOrdem::EmEnvio,
                EstadoOrdem::Incerta,
                EstadoOrdem::EmConciliacao,
            ],
        ),
    ];
    for (alvo, caminho) in caminhos {
        let mut b = Banco::em_memoria().unwrap();
        posicao(&mut b, "a", "ca", "2", "60");
        b.registrar_fill(&manual("m1", "0.5", 10)).unwrap();
        let mut n = nova("s", "cs");
        n.qtd = d("2");
        n.lado = LadoOrdem::Venda;
        b.inserir_intencao("binance", &Intencao::nova(n).unwrap(), None)
            .unwrap();
        for (i, e) in caminho.iter().enumerate() {
            let em = t(11 + i64::try_from(i).unwrap());
            if *e == EstadoOrdem::EmEnvio {
                b.iniciar_envio(&did("s"), em).unwrap();
            } else {
                b.transicionar(&did("s"), *e, em).unwrap();
            }
        }
        assert_eq!(estado(&b, "s"), alvo);
        assert_eq!(livres(&b), vec![("m1".to_owned(), d("0.5"))], "{alvo:?}");
        let r = b.liberar_venda_manual(&pedido_lib("0.5"), t(20));
        assert!(
            matches!(&r, Err(ErroArmazenamento::LiberacaoRecusada(m)) if m.contains("sem desfecho")),
            "{alvo:?}: {r:?}"
        );
        assert!(liberacoes(&b).is_empty(), "{alvo:?}");
        assert_eq!(posicoes(&b)[0].qtd, d("2"), "{alvo:?}");
        assert_eq!(res(&b, "a").devolvido, Decimal::ZERO, "{alvo:?}");
        assert_eq!(livres(&b), vec![("m1".to_owned(), d("0.5"))], "{alvo:?}");
    }
}

// --- R8.D2: futuros --------------------------------------------------------------------------

fn nova_f(decisao: &str, cid: &str, lado: LadoOrdem, qtd: &str) -> NovaIntencao {
    NovaIntencao {
        mercado: Mercado::Futuros,
        lado,
        qtd: d(qtd),
        ..nova(decisao, cid)
    }
}

/// Entrada de futuros protegida, com reserva de 20 USDT de margem.
fn entrada_f(b: &mut Banco, dd: &str, cid: &str, lado: LadoOrdem, stop: &str) {
    b.inserir_entrada_protegida(
        "binance",
        &Intencao::nova(nova_f(dd, cid, lado, "2")).unwrap(),
        &reserva("20"),
        &protecao(stop, None),
        |_| Ok::<(), String>(()),
    )
    .unwrap()
    .unwrap();
}

fn fill_f(cid: &str, id_negocio: &str, lado: LadoOrdem, qtd: &str, preco: &str) -> Fill {
    Fill {
        mercado: Mercado::Futuros,
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ..fill(id_negocio, lado, qtd, preco)
    }
}

fn posicoes_f(b: &Banco) -> Vec<PosicaoAberta> {
    b.posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Futuros)
        .unwrap()
}

/// O stop na corretora (STOP_MARKET reduceOnly) de uma entrada.
fn stop_f(dd: &str, cid: &str, lado: LadoOrdem, qtd: &str, disparo: &str) -> Intencao {
    let mut n = nova_f(dd, cid, lado, qtd);
    n.tipo = TipoOrdem::StopMercado {
        disparo: d(disparo),
    };
    n.reduzir_apenas = true;
    Intencao::nova(n).unwrap()
}

fn total_intencoes(b: &Banco) -> i64 {
    b.conn
        .query_row("SELECT count(*) FROM intencoes", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn banco_na_versao_8_sobe_para_a_9_sem_perder_razao_nem_divergencias() {
    let p = Pasta::nova();
    {
        let mut c = Connection::open(p.banco()).unwrap();
        c.pragma_update(None, "foreign_keys", "ON").unwrap();
        assert_eq!(migracoes::migrar_ate(&mut c, 8).unwrap(), 8);
        c.execute_batch(
            "INSERT INTO fills (venue, ambiente, conta, mercado, simbolo, id_negocio, id_ordem,
                 id_externo, lado, qtd, preco, comissao, ativo_comissao, em, registrado_em)
             VALUES ('binance', 'demo', 'principal', 'spot', 'BTC/USDT', 'n1', 'o1', 'c1',
                 'compra', '1', '10', '0.1', 'USDT', '2026-01-01T00:00:00Z',
                 '2026-01-01T00:00:00Z');
             INSERT INTO lancamentos (id, origem, fill_id, venue, ambiente, conta, ativo, motivo,
                 valor, registrado_em) VALUES (7, 'fill/x', 1, 'binance', 'demo', 'principal',
                 'USDT', 'negocio', '-10', '2026-01-01T00:00:00Z');
             INSERT INTO lancamentos (id, origem, fill_id, venue, ambiente, conta, ativo, motivo,
                 valor, registrado_em, estorno_de) VALUES (9, 'estorno/x', NULL, 'binance',
                 'demo', 'principal', 'USDT', 'ajuste', '10', '2026-01-01T00:00:00Z', 7);
             INSERT INTO divergencias_fill (fill_id, id_externo, lado, qtd, preco, comissao,
                 ativo_comissao, registrado_em) VALUES (1, 'c1', 'compra', '2', '10', '0.1',
                 'USDT', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
    }
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert_eq!(b.versao_esquema().unwrap(), 9);
    let ids: Vec<(i64, Option<i64>)> = b
        .conn
        .prepare("SELECT id, estorno_de FROM lancamentos ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, vec![(7, None), (9, Some(7))], "mesmos ids e estorno");
    let l = b.lancamentos().unwrap();
    assert_eq!(
        (l[0].motivo.as_str(), l[0].valor, l[1].valor),
        ("negocio", d("-10"), d("10"))
    );
    let dv = b.divergencias_fill_desde(0).unwrap();
    assert_eq!(dv.len(), 1);
    assert_eq!(
        (dv[0].recebido.qtd, dv[0].recebido.pnl_realizado),
        (d("2"), d("0"))
    );
    assert_eq!(dv[0].gravado.pnl_realizado, d("0"));
    let f = b
        .fills_da_ordem(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &cid1(),
        )
        .unwrap();
    assert_eq!(f[0].pnl_realizado, d("0"));
    // A autorreferência aponta para a tabela nova, as chaves batem e os gatilhos voltaram.
    let sql: String = b
        .conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name = 'lancamentos'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!sql.contains("_v9"), "{sql}");
    let tabelas: i64 = b
        .conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE '%_v9'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tabelas, 0);
    let violacoes: i64 = b
        .conn
        .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(violacoes, 0);
    assert!(
        b.conn
            .execute(
                "INSERT INTO lancamentos (origem, venue, ambiente, conta, ativo, motivo, valor,
                     registrado_em, estorno_de) VALUES ('x', 'b', 'demo', 'c', 'USDT', 'ajuste',
                     '1', 'x', 999)",
                []
            )
            .is_err(),
        "estorno de lançamento que não existe"
    );
    for sql in [
        "UPDATE lancamentos SET valor = '0'",
        "DELETE FROM lancamentos",
        "UPDATE divergencias_fill SET qtd = '9'",
        "DELETE FROM divergencias_fill",
        "INSERT INTO lancamentos (origem, venue, ambiente, conta, ativo, motivo, valor,
             registrado_em) VALUES ('y', 'b', 'demo', 'c', 'USDT', 'outro', '1', 'x')",
    ] {
        assert!(b.conn.execute(sql, []).is_err(), "{sql}");
    }
    // Os motivos novos entram.
    b.registrar_fill(&fill_f("c9", "n9", LadoOrdem::Venda, "1", "10"))
        .unwrap();
}

#[test]
fn fill_de_futuros_lanca_pnl_e_taxa_na_margem_e_nao_move_base_nem_cotacao() {
    let mut b = Banco::em_memoria().unwrap();
    let mut f = fill_f("c1", "n1", LadoOrdem::Venda, "1", "100");
    f.pnl_realizado = d("-3.5");
    f.comissao = d("0.2");
    assert!(b.registrar_fill(&f).unwrap());
    let l = b.lancamentos().unwrap();
    let resumo: Vec<(&str, &str, Decimal)> = l
        .iter()
        .map(|l| (l.ativo.as_str(), l.motivo.as_str(), l.valor))
        .collect();
    assert_eq!(
        resumo,
        vec![
            ("USDT", "pnl_realizado", d("-3.5")),
            ("USDT", "taxa", d("-0.2"))
        ]
    );
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "USDT")
            .unwrap(),
        d("-3.7")
    );
    let lido = b
        .fills_da_ordem(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Futuros,
            &cid1(),
        )
        .unwrap();
    assert_eq!(lido, vec![f.clone()]);
    // Sem PnL (fill que abre), só a taxa; nada de base.
    let mut g = fill_f("c1", "n2", LadoOrdem::Compra, "1", "100");
    g.comissao = d("0.1");
    b.registrar_fill(&g).unwrap();
    assert_eq!(b.lancamentos().unwrap().len(), 3);
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "BTC")
            .unwrap(),
        d("0")
    );
    // O mesmo negócio com outro PnL é divergência; igual, não.
    assert!(!b.registrar_fill(&f).unwrap());
    assert_eq!(b.total_divergencias_fill().unwrap(), 0);
    let mut outro = f.clone();
    outro.pnl_realizado = d("-3.6");
    assert!(!b.registrar_fill(&outro).unwrap());
    let dv = b.divergencias_fill_desde(0).unwrap();
    assert_eq!(dv.len(), 1);
    assert_eq!(
        (dv[0].gravado.pnl_realizado, dv[0].recebido.pnl_realizado),
        (d("-3.5"), d("-3.6"))
    );
    assert_eq!(b.lancamentos().unwrap().len(), 3, "vale o gravado");
    // Spot com PnL é erro e não grava nada.
    let mut s = fill("n3", LadoOrdem::Venda, "1", "100");
    s.pnl_realizado = d("1");
    assert!(matches!(
        b.registrar_fill(&s),
        Err(ErroArmazenamento::Invalida(_))
    ));
    assert_eq!(b.total_fills().unwrap(), 2);
}

#[test]
fn futuros_tem_posicao_vendida_e_o_spot_nao() {
    use LadoOrdem::{Compra, Venda};
    let mut b = Banco::em_memoria().unwrap();
    entrada_f(&mut b, "v1", "cv1", Venda, "110");
    b.registrar_fill(&fill_f("cv1", "n1", Venda, "2", "100"))
        .unwrap();
    // Comissão em BTC não muda o tamanho em futuros (no spot mudaria).
    let mut com_base = fill_f("cv1", "n2", Venda, "0", "100");
    com_base.qtd = d("0.000001");
    com_base.comissao = d("0.5");
    com_base.ativo_comissao = "BTC".into();
    b.registrar_fill(&com_base).unwrap();
    let p = posicoes_f(&b);
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Vendido, d("2.000001")));
    assert_eq!(p[0].decision_id_entrada, did("v1"));
    assert_eq!(p[0].protecao, Some(protecao("110", None)));
    assert_eq!(p[0].entrada, d("100"));
    // Uma entrada de compra mais nova, com fill menor que a vendida: a posição continua
    // vendida, e a entrada que vale é a de venda (não a mais recente).
    entrada_f(&mut b, "c0", "cc0", Compra, "90");
    b.registrar_fill(&fill_f("cc0", "n2b", Compra, "0.25", "100"))
        .unwrap();
    let p = posicoes_f(&b);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Vendido, d("1.750001")));
    assert_eq!(p[0].decision_id_entrada, did("v1"));
    assert_eq!(p[0].protecao, Some(protecao("110", None)));
    b.registrar_fill(&fill_f("cc0", "n2c", Venda, "0.25", "100"))
        .unwrap();
    // Uma saída do robô (compra) fecha parte e devolve a margem na proporção.
    b.inserir_intencao(
        "binance",
        &Intencao::nova(nova_f("s1", "cs1", Compra, "0.5")).unwrap(),
        None,
    )
    .unwrap();
    b.registrar_fill(&fill_f("cs1", "n3", Compra, "0.5", "90"))
        .unwrap();
    let p = posicoes_f(&b);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Vendido, d("1.500001")));
    assert_eq!(res(&b, "v1").devolvido, d("5"), "20 × 0,5 / 2");
    // Uma compra manual não conta; a saída do resto zera.
    b.registrar_fill(&fill_f("web1", "n4", Compra, "9", "90"))
        .unwrap();
    assert_eq!(posicoes_f(&b)[0].qtd, d("1.500001"));
    b.inserir_intencao(
        "binance",
        &Intencao::nova(nova_f("s2", "cs2", Compra, "1.500001")).unwrap(),
        None,
    )
    .unwrap();
    b.registrar_fill(&fill_f("cs2", "n5", Compra, "1.500001", "90"))
        .unwrap();
    assert!(posicoes_f(&b).is_empty());
    // Depois, uma comprada no mesmo símbolo usa a entrada de compra, não a de venda.
    entrada_f(&mut b, "c1", "cc1", Compra, "80");
    b.registrar_fill(&fill_f("cc1", "n6", Compra, "1", "95"))
        .unwrap();
    let p = posicoes_f(&b);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Comprado, d("1")));
    assert_eq!(p[0].decision_id_entrada, did("c1"));
    assert_eq!(p[0].protecao, Some(protecao("80", None)));
    // E a vendida que voltar usa a de venda mais recente com fill.
    b.inserir_intencao(
        "binance",
        &Intencao::nova(nova_f("s3", "cs3", Venda, "1")).unwrap(),
        None,
    )
    .unwrap();
    b.registrar_fill(&fill_f("cs3", "n7", Venda, "1", "95"))
        .unwrap();
    entrada_f(&mut b, "v2", "cv2", Venda, "120");
    b.registrar_fill(&fill_f("cv2", "n8", Venda, "0.3", "101"))
        .unwrap();
    let p = posicoes_f(&b);
    assert_eq!((p[0].lado, p[0].qtd), (Lado::Vendido, d("0.3")));
    assert_eq!(p[0].decision_id_entrada, did("v2"));
    b.registrar_fill(&fill_f("web2", "n9", Venda, "0.1", "101"))
        .unwrap();
    // Spot: venda além da posição do robô não vira vendida.
    let mut n = nova("e1", "ce1");
    n.qtd = d("1");
    b.inserir_entrada("binance", &Intencao::nova(n).unwrap(), Some(&reserva("10")))
        .unwrap();
    let mut s = fill("m1", Compra, "1", "10");
    s.client_order_id = ClientOrderId::novo("ce1").unwrap();
    b.registrar_fill(&s).unwrap();
    b.inserir_intencao(
        "binance",
        &Intencao::nova(NovaIntencao {
            lado: Venda,
            qtd: d("3"),
            ..nova("x1", "cx1")
        })
        .unwrap(),
        None,
    )
    .unwrap();
    let mut v = fill("m2", Venda, "3", "10");
    v.client_order_id = ClientOrderId::novo("cx1").unwrap();
    b.registrar_fill(&v).unwrap();
    assert!(posicoes(&b).is_empty());
    // Nem com uma entrada de venda no spot.
    b.inserir_entrada(
        "binance",
        &Intencao::nova(NovaIntencao {
            lado: Venda,
            qtd: d("1"),
            ..nova("ev1", "cev1")
        })
        .unwrap(),
        Some(&reserva("10")),
    )
    .unwrap();
    let mut ev = fill("m3", Venda, "1", "10");
    ev.client_order_id = ClientOrderId::novo("cev1").unwrap();
    b.registrar_fill(&ev).unwrap();
    assert!(posicoes(&b).is_empty());
    assert!(
        b.vendas_manuais_livres(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Futuros,
            &btc()
        )
        .unwrap()
        .is_empty(),
        "vendida não tem vendas manuais a liberar"
    );
}

#[test]
fn stop_na_corretora_e_vinculado_a_entrada_e_conferido() {
    use LadoOrdem::{Compra, Venda};
    let mut b = Banco::em_memoria().unwrap();
    entrada_f(&mut b, "e1", "ce1", Compra, "90");
    let recusa = |b: &mut Banco, entrada: &str, s: &Intencao, trecho: &str| {
        let antes = total_intencoes(b);
        match b.inserir_stop_da_entrada("binance", &did(entrada), s) {
            Err(ErroArmazenamento::StopRecusado(m)) => assert!(m.contains(trecho), "{m}"),
            outro => panic!("esperava recusa com {trecho:?}, veio {outro:?}"),
        }
        assert_eq!(total_intencoes(b), antes, "nada gravado");
    };
    let bom = stop_f("st1", "cst1", Venda, "1.5", "90");
    recusa(&mut b, "e1", &bom, "sem fill");
    b.registrar_fill(&fill_f("ce1", "n1", Compra, "1.5", "100"))
        .unwrap();
    recusa(&mut b, "nada", &bom, "desconhecida");
    recusa(
        &mut b,
        "e1",
        &stop_f("st1", "cst1", Venda, "1.6", "90"),
        "maior",
    );
    recusa(
        &mut b,
        "e1",
        &stop_f("st1", "cst1", Venda, "1.5", "89"),
        "diferente",
    );
    recusa(
        &mut b,
        "e1",
        &stop_f("st1", "cst1", Compra, "1.5", "90"),
        "fechar",
    );
    let mut mercado = nova_f("st1", "cst1", Venda, "1.5");
    mercado.reduzir_apenas = true;
    recusa(
        &mut b,
        "e1",
        &Intencao::nova(mercado).unwrap(),
        "STOP_MARKET",
    );
    let mut outra_conta = nova_f("st1", "cst1", Venda, "1.5");
    outra_conta.tipo = TipoOrdem::StopMercado { disparo: d("90") };
    outra_conta.reduzir_apenas = true;
    outra_conta.conta = "outra".into();
    recusa(
        &mut b,
        "e1",
        &Intencao::nova(outra_conta).unwrap(),
        "outra venue",
    );
    let mut outro_simbolo = nova_f("st1", "cst1", Venda, "1.5");
    outro_simbolo.tipo = TipoOrdem::StopMercado { disparo: d("90") };
    outro_simbolo.reduzir_apenas = true;
    outro_simbolo.simbolo = Simbolo::novo("ETH", "USDT").unwrap();
    recusa(
        &mut b,
        "e1",
        &Intencao::nova(outro_simbolo).unwrap(),
        "símbolo",
    );
    match b.inserir_stop_da_entrada("outra", &did("e1"), &bom) {
        Err(ErroArmazenamento::StopRecusado(m)) => assert!(m.contains("outra venue"), "{m}"),
        outro => panic!("{outro:?}"),
    }
    // Entrada sem proteção, intenção que não é entrada e entrada do spot.
    b.inserir_entrada(
        "binance",
        &Intencao::nova(nova_f("e2", "ce2", Compra, "1")).unwrap(),
        Some(&reserva("10")),
    )
    .unwrap();
    b.registrar_fill(&fill_f("ce2", "n2", Compra, "1", "100"))
        .unwrap();
    recusa(
        &mut b,
        "e2",
        &stop_f("st2", "cst2", Venda, "1", "90"),
        "proteção",
    );
    b.inserir_intencao(
        "binance",
        &Intencao::nova(nova_f("x1", "cx1", Venda, "1")).unwrap(),
        None,
    )
    .unwrap();
    recusa(
        &mut b,
        "x1",
        &stop_f("st2", "cst2", Venda, "1", "90"),
        "não é entrada",
    );
    entrada_protegida(&mut b, "sp1", "csp1", &protecao("9", None));
    recusa(
        &mut b,
        "sp1",
        &stop_f("st2", "cst2", Venda, "1", "9"),
        "só em futuros",
    );
    assert_eq!(b.stop_da_entrada(&did("e1")).unwrap(), None);

    // O certo grava o stop em PREPARADA e o vínculo; um segundo é recusado.
    b.inserir_stop_da_entrada("binance", &did("e1"), &bom)
        .unwrap();
    let g = b.stop_da_entrada(&did("e1")).unwrap().unwrap();
    assert_eq!(g.intencao, bom);
    assert_eq!(g.venue, "binance");
    assert_eq!(b.stop_da_entrada(&did("e2")).unwrap(), None);
    recusa(
        &mut b,
        "e1",
        &stop_f("st3", "cst3", Venda, "1", "90"),
        "já tem stop",
    );
    // De novo a mesma decisão: recusada pelo vínculo antes de chegar ao Duplicada.
    recusa(&mut b, "e1", &bom, "já tem stop");
    for sql in [
        "UPDATE stops_corretora SET criado_em = 'x'",
        "DELETE FROM stops_corretora",
    ] {
        assert!(b.conn.execute(sql, []).is_err(), "{sql}");
    }
    // O stop não é entrada: não bloqueia nem conta como entrada, e o fill dele fecha a
    // posição e devolve a margem como uma saída.
    let p = posicoes_f(&b);
    assert_eq!(p.len(), 1);
    assert_eq!(
        p[0].decision_id_entrada,
        did("e2"),
        "a entrada mais recente com fill"
    );
    b.registrar_fill(&fill_f("cst1", "n3", Venda, "1.5", "89"))
        .unwrap();
    assert_eq!(posicoes_f(&b)[0].qtd, d("1"));
    assert_eq!(res(&b, "e1").devolvido, d("15"), "20 × 1,5 / 2");
}

#[test]
fn funding_e_gravado_uma_vez_com_lancamento_e_nao_muda() {
    let mut b = Banco::em_memoria().unwrap();
    let fd = |simbolo: &str, em: i64, valor: &str| Funding {
        venue: "binance".into(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        simbolo: simbolo.parse().unwrap(),
        id_externo: format!("tran-{simbolo}-{em}"),
        valor: d(valor),
        ativo: "USDT".into(),
        em: t(em),
    };
    let a = fd("BTC/USDT", 0, "-0.02");
    assert_eq!(b.registrar_funding(&a).unwrap(), ResultadoFunding::Novo);
    assert_eq!(b.registrar_funding(&a).unwrap(), ResultadoFunding::Repetido);
    let l = b.lancamentos().unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(
        (l[0].ativo.as_str(), l[0].motivo.as_str(), l[0].valor),
        ("USDT", "funding", d("-0.02"))
    );
    assert!(
        l[0].origem
            .starts_with("funding/binance/demo/principal/BTC/USDT/")
    );
    // Outro valor (ou outro id) no mesmo símbolo e instante: o gravado vale.
    for outro in [
        fd("BTC/USDT", 0, "-0.03"),
        Funding {
            id_externo: "outro".into(),
            ..a.clone()
        },
        Funding {
            ativo: "USDC".into(),
            ..a.clone()
        },
    ] {
        assert_eq!(
            b.registrar_funding(&outro).unwrap(),
            ResultadoFunding::Divergente { gravado: a.clone() }
        );
    }
    assert_eq!(b.lancamentos().unwrap().len(), 1);
    // Outro símbolo no mesmo instante, ou o mesmo em outro instante, é outro pagamento.
    let e = fd("ETH/USDT", 0, "0.5");
    let z = fd("BTC/USDT", 8, "0");
    assert_eq!(b.registrar_funding(&e).unwrap(), ResultadoFunding::Novo);
    assert_eq!(b.registrar_funding(&z).unwrap(), ResultadoFunding::Novo);
    assert_eq!(b.lancamentos().unwrap().len(), 2, "funding zero não lança");
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "USDT")
            .unwrap(),
        d("0.48")
    );
    assert_eq!(
        b.fundings("binance", Ambiente::Demo, "principal").unwrap(),
        vec![a.clone(), e, z]
    );
    assert!(
        b.fundings("binance", Ambiente::Producao, "principal")
            .unwrap()
            .is_empty()
    );
    assert!(
        b.fundings("binance", Ambiente::Demo, "outra")
            .unwrap()
            .is_empty()
    );
    let mut vazio = a.clone();
    vazio.id_externo = " ".into();
    assert!(matches!(
        b.registrar_funding(&vazio),
        Err(ErroArmazenamento::Invalida(_))
    ));
    for sql in ["UPDATE funding SET valor = '0'", "DELETE FROM funding"] {
        assert!(b.conn.execute(sql, []).is_err(), "{sql}");
    }
}
