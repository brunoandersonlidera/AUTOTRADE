use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use autotrade_armazenamento::ComandoOperador;
use autotrade_dominio::{
    Ambiente, ClientOrderId, Decimal, LadoOrdem, Mercado, NovaIntencao, Simbolo, TipoOrdem,
};
use autotrade_exchange::{Comportamento, EstadoRemoto, ExchangeFalsa, Metodo, PedidoOrdem};
use chrono::TimeZone;

use super::*;
use crate::emissor::{
    Decisao, Finalidade, PedidoEmissao, ResultadoEmissao, client_order_id, decision_id, emitir,
};

struct Pasta(PathBuf);

impl Pasta {
    fn nova() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "autotrade-reconc-{}-{}",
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

fn params() -> ParametrosReconciliacao {
    ParametrosReconciliacao {
        consultas_inconclusivas: 3,
        intervalo_entre_consultas: Duration::from_secs(30),
        espera_em_envio: Duration::from_secs(10),
    }
}

fn decisao(hora: u32, lado: LadoOrdem, finalidade: Finalidade) -> Decisao {
    Decisao {
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: btc(),
        candle_em: Utc.with_ymd_and_hms(2026, 12, 29, hora, 0, 0).unwrap(),
        lado,
        finalidade,
    }
}

fn pedido_de(dec: Decisao) -> PedidoEmissao {
    PedidoEmissao {
        decisao: dec,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.01"),
        reduzir_apenas: false,
        versao_politica: "risco-v1".into(),
        reserva: None,
    }
}

fn pedido() -> PedidoEmissao {
    pedido_de(decisao(10, LadoOrdem::Compra, Finalidade::Entrada))
}

/// A entrada de 0,01 BTC com reserva de 500 USDT.
fn com_reserva(mut p: PedidoEmissao) -> PedidoEmissao {
    p.reserva = Some(autotrade_armazenamento::NovaReserva {
        ativo: "USDT".into(),
        valor: d("500"),
    });
    p
}

fn reserva(b: &Banco, d: &DecisionId) -> (Decimal, Decimal, String) {
    let r = b.reserva(d).unwrap().unwrap();
    (r.liberado, r.convertido, r.estado)
}

fn did() -> DecisionId {
    decision_id(&pedido().decisao).unwrap()
}

fn stop_futuros() -> PedidoEmissao {
    let mut dec = decisao(10, LadoOrdem::Venda, Finalidade::Stop);
    dec.mercado = Mercado::Futuros;
    PedidoEmissao {
        tipo: TipoOrdem::StopMercado {
            disparo: d("48000"),
        },
        reduzir_apenas: true,
        ..pedido_de(dec)
    }
}

fn falsa() -> ExchangeFalsa {
    let f = ExchangeFalsa::nova();
    // A posição comprada de futuros que os stops `reduceOnly` dos testes fecham (R8.D2).
    f.definir_preco(&btc(), d("50000"))
        .definir_conta("binance", "principal")
        .definir_posicao_futuros(&btc(), d("1"), d("50000"));
    f
}

fn estado(b: &Banco, did: &DecisionId) -> EstadoOrdem {
    b.intencao(did).unwrap().unwrap().intencao.estado()
}

fn ciclo(b: &mut Banco, f: &ExchangeFalsa, s: i64) -> RelatorioReconciliacao {
    reconciliar(b, f, "binance", &params(), t(s)).unwrap()
}

/// Intenção gravada em `EM_ENVIO` (o processo caiu antes de anotar a resposta). Se
/// `na_corretora`, a ordem chegou à corretora antes da queda.
fn em_envio_apos_queda(b: &mut Banco, f: &ExchangeFalsa, na_corretora: bool) -> DecisionId {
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
    if na_corretora {
        f.criar_ordem(&PedidoOrdem::da_intencao(&i)).unwrap();
    }
    did
}

fn em_conciliacao_com_ordem_oculta(b: &mut Banco, f: &ExchangeFalsa) -> DecisionId {
    f.programar(Comportamento::AceitarETimeout);
    emitir(b, f, "binance", &pedido(), t(0)).unwrap();
    f.ocultar_consultas(3);
    for s in [30, 60, 90] {
        ciclo(b, f, s);
    }
    assert_eq!(estado(b, &did()), EstadoOrdem::EmConciliacao);
    did()
}

// --- aceite da R4 ----------------------------------------------------------------------------

/// Aceite da frentes-rust: aceita + timeout + reinício (nova conexão SQLite) = 1 chamada a
/// `criar_ordem` e 1 posição; evento repetido = 1 contabilização.
#[test]
fn aceite_timeout_reinicio_uma_chamada_uma_posicao() {
    let p = Pasta::nova();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    {
        let mut b = Banco::abrir(&p.banco()).unwrap();
        let r = emitir(&mut b, &f, "binance", &com_reserva(pedido()), t(0)).unwrap();
        assert!(matches!(r, ResultadoEmissao::Incerta { .. }));
        // R5.D2: a reserva fica ativa enquanto o desfecho é desconhecido
        assert_eq!(reserva(&b, &did()).2, "ATIVA");
    }
    // Reinício: o reconciliador roda antes de qualquer emissão.
    let mut b = Banco::abrir(&p.banco()).unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(
        rel.itens,
        vec![ItemReconciliacao {
            decision_id: did(),
            antes: EstadoOrdem::Incerta,
            depois: EstadoOrdem::Preenchida,
            caminho: vec![EstadoOrdem::Preenchida],
            consulta: Some(ResultadoConsulta::Achada),
        }]
    );
    assert_eq!(rel.fills_novos, 1);
    // O laço recalcula a mesma decisão: não envia.
    assert!(matches!(
        emitir(&mut b, &f, "binance", &pedido(), t(61)).unwrap(),
        ResultadoEmissao::JaExistia {
            estado: EstadoOrdem::Preenchida,
            ..
        }
    ));
    // Mais ciclos e outro reinício: nada pendente, nada contado de novo.
    assert!(ciclo(&mut b, &f, 120).itens.is_empty());
    drop(b);
    let mut b = Banco::abrir(&p.banco()).unwrap();
    assert!(ciclo(&mut b, &f, 180).itens.is_empty());

    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    assert_eq!(f.ordens().len(), 1);
    assert_eq!(
        reserva(&b, &did()),
        (d("0"), d("500"), "CONVERTIDA".to_owned()),
        "preenchida pela reconciliação: a reserva vira posição"
    );
    // 1 posição: uma intenção de entrada preenchida, um fill, saldo da base = quantidade.
    assert_eq!(
        b.intencoes_nos_estados(&[EstadoOrdem::Preenchida])
            .unwrap()
            .len(),
        1
    );
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(b.lancamentos().unwrap().len(), 2);
    assert_eq!(
        b.saldo_lancado("binance", Ambiente::Demo, "principal", "BTC")
            .unwrap(),
        d("0.01")
    );
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

#[test]
fn fill_lido_de_novo_conta_uma_vez() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    // O ciclo acha a ordem e grava o fill. Depois, com o cursor apontando para um negócio
    // que a corretora não conhece, a leitura recomeça do início e traz o mesmo fill de novo.
    ciclo(&mut b, &f, 60);
    b.gravar_cursor(
        "negocios|binance|Demo|principal|spot|BTC/USDT",
        "nao-existe",
        t(61),
    )
    .unwrap();
    let i = b.intencao(&did()).unwrap().unwrap().intencao;
    assert_eq!(
        sincronizar_fills(&mut b, &f, "binance", &i, t(62)).unwrap(),
        0
    );
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(b.lancamentos().unwrap().len(), 2);
}

// --- EM_ENVIO no início ----------------------------------------------------------------------

#[test]
fn em_envio_com_ordem_na_corretora_e_resolvido_sem_reenvio() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let did = em_envio_apos_queda(&mut b, &f, true);
    // Envio recente: pode estar em andamento; não consulta.
    let rel = ciclo(&mut b, &f, 5);
    assert_eq!(rel.itens[0].consulta, None);
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 0);
    let rel = ciclo(&mut b, &f, 20);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Preenchida);
    assert_eq!(
        f.chamadas(Metodo::CriarOrdem),
        1,
        "só a chamada de antes da queda"
    );
    assert_eq!(b.total_fills().unwrap(), 1);
    assert_eq!(
        b.ordem(&did)
            .unwrap()
            .unwrap()
            .id_ordem_corretora
            .as_deref(),
        Some("o-1")
    );
}

#[test]
fn em_envio_sem_ordem_vai_a_conciliacao_bloqueia_e_nunca_rejeita_sozinho() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let did = em_envio_apos_queda(&mut b, &f, false);
    assert_eq!(ciclo(&mut b, &f, 20).itens[0].depois, EstadoOrdem::Incerta);
    // Consultas coladas não contam como espaçadas.
    ciclo(&mut b, &f, 21);
    ciclo(&mut b, &f, 22);
    assert_eq!(estado(&b, &did), EstadoOrdem::Incerta);
    ciclo(&mut b, &f, 50);
    assert_eq!(estado(&b, &did), EstadoOrdem::Incerta);
    assert_eq!(
        ciclo(&mut b, &f, 80).itens[0].depois,
        EstadoOrdem::EmConciliacao
    );

    // Símbolo bloqueado para entradas; saída segue.
    let entrada = pedido_de(decisao(11, LadoOrdem::Compra, Finalidade::Entrada));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &entrada, t(81)).unwrap(),
        ResultadoEmissao::Bloqueada { .. }
    ));
    assert_eq!(
        b.intencao(&decision_id(&entrada.decisao).unwrap()).unwrap(),
        None
    );
    let saida = pedido_de(decisao(11, LadoOrdem::Venda, Finalidade::Saida));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &saida, t(82)).unwrap(),
        ResultadoEmissao::Aceita { .. }
    ));

    // Obrigação 1 da revisão R4.D1: muitos ciclos negativos ou com falha não rejeitam.
    for k in 0..40 {
        if k % 2 == 0 {
            f.falhar_consultas(1);
        }
        ciclo(&mut b, &f, 120 + 31 * k);
        assert_eq!(estado(&b, &did), EstadoOrdem::EmConciliacao, "ciclo {k}");
    }
    assert!(b.comandos_operador(&did).unwrap().is_empty());

    // Só o operador rejeita, com registro; o símbolo volta a aceitar entradas.
    b.rejeitar_por_operador(
        &did,
        &ComandoOperador {
            autor: "dono".into(),
            motivo: "conferido na corretora: não existe".into(),
        },
        t(5000),
    )
    .unwrap();
    assert_eq!(estado(&b, &did), EstadoOrdem::Rejeitada);
    assert!(matches!(
        emitir(&mut b, &f, "binance", &entrada, t(5001)).unwrap(),
        ResultadoEmissao::Aceita { .. }
    ));
    assert_eq!(
        f.chamadas(Metodo::CriarOrdem),
        2,
        "saída e entrada; nenhum reenvio"
    );
}

#[test]
fn consulta_sempre_falhando_nunca_rejeita() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    f.falhar_consultas(1000);
    for k in 1..=60 {
        let rel = ciclo(&mut b, &f, 31 * k);
        let e = rel.itens[0].depois;
        assert_ne!(e, EstadoOrdem::Rejeitada, "ciclo {k}");
        let esperado = if k < 3 {
            EstadoOrdem::Incerta
        } else {
            EstadoOrdem::EmConciliacao
        };
        assert_eq!(e, esperado, "ciclo {k}");
    }
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}

// --- INCERTA ---------------------------------------------------------------------------------

/// Obrigação 2 da revisão R4.D1: INCERTA → REJEITADA só com a corretora mostrando a rejeição.
#[test]
fn incerta_so_vira_rejeitada_com_prova_da_corretora() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    f.forcar_estado(
        &btc(),
        &client_order_id(&did()).unwrap(),
        EstadoRemoto::Rejeitada,
    )
    .unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Rejeitada);
    assert_eq!(rel.itens[0].consulta, Some(ResultadoConsulta::Achada));

    // Sem prova (não encontrada), nunca.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    for k in 1..=20 {
        assert_ne!(
            ciclo(&mut b, &f, 31 * k).itens[0].depois,
            EstadoOrdem::Rejeitada
        );
    }
}

#[test]
fn visibilidade_atrasada_resolve_antes_de_conciliar() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    f.ocultar_consultas(2);
    assert_eq!(ciclo(&mut b, &f, 30).itens[0].depois, EstadoOrdem::Incerta);
    assert_eq!(ciclo(&mut b, &f, 60).itens[0].depois, EstadoOrdem::Incerta);
    assert_eq!(
        ciclo(&mut b, &f, 90).itens[0].depois,
        EstadoOrdem::Preenchida
    );
}

#[test]
fn cancelada_na_corretora_vai_direto_r15() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    let p = stop_futuros();
    emitir(&mut b, &f, "binance", &p, t(0)).unwrap();
    let did = decision_id(&p.decisao).unwrap();
    f.forcar_estado(
        &btc(),
        &client_order_id(&did).unwrap(),
        EstadoRemoto::Cancelada,
    )
    .unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Cancelada);
    // R15: direto de INCERTA, sem passar por EM_CONCILIACAO.
    assert_eq!(rel.itens[0].caminho, vec![EstadoOrdem::Cancelada]);
    assert_eq!(rel.fills_novos, 0);
}

#[test]
fn parcial_e_expirada_achada_converte_e_libera_o_resto() {
    // R9 de ponta a ponta: ordem a mercado com 0,004 de 0,01 executado e o resto expirado
    // (mercado sem liquidez), com a resposta perdida. Reserva 500 → converte 200 e libera 300,
    // na reconciliação.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarParcialETimeout { qtd: d("0.004") });
    emitir(&mut b, &f, "binance", &com_reserva(pedido()), t(0)).unwrap();
    let cid = client_order_id(&did()).unwrap();
    f.forcar_estado(&btc(), &cid, EstadoRemoto::Expirada)
        .unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(rel.itens[0].caminho, vec![EstadoOrdem::Expirada]);
    assert_eq!(rel.fills_novos, 1);
    assert_eq!(
        reserva(&b, &did()),
        (d("300"), d("200"), "CONVERTIDA".to_owned())
    );
    // P7: os 200 da posição aberta seguem comprometidos até a saída
    assert_eq!(
        b.exposicao_reservada("binance", Ambiente::Demo, "principal", "USDT")
            .unwrap()
            .reservado,
        d("200")
    );
}

#[test]
fn parcial_achada_grava_executado() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    let p = stop_futuros();
    emitir(&mut b, &f, "binance", &p, t(0)).unwrap();
    let did = decision_id(&p.decisao).unwrap();
    let cid: ClientOrderId = client_order_id(&did).unwrap();
    f.preencher(&btc(), &cid, d("0.004")).unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Parcial);
    assert_eq!(rel.fills_novos, 1);
    assert_eq!(b.ordem(&did).unwrap().unwrap().qtd_executada, d("0.004"));
}

// --- EM_CONCILIACAO --------------------------------------------------------------------------

#[test]
fn em_conciliacao_achada_depois_sai_para_o_estado_da_corretora() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let did = em_conciliacao_com_ordem_oculta(&mut b, &f);
    assert!(
        b.simbolo_bloqueado(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &btc()
        )
        .unwrap()
    );
    let rel = ciclo(&mut b, &f, 120);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::Preenchida);
    assert_eq!(rel.fills_novos, 1);
    assert_eq!(estado(&b, &did), EstadoOrdem::Preenchida);
    assert!(
        !b.simbolo_bloqueado(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &btc()
        )
        .unwrap()
    );
}

#[test]
fn em_conciliacao_com_rejeicao_na_corretora_espera_o_operador() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let did = em_conciliacao_com_ordem_oculta(&mut b, &f);
    f.forcar_estado(
        &btc(),
        &client_order_id(&did).unwrap(),
        EstadoRemoto::Rejeitada,
    )
    .unwrap();
    for k in 0..5 {
        let rel = ciclo(&mut b, &f, 120 + 31 * k);
        assert_eq!(rel.itens[0].consulta, Some(ResultadoConsulta::Achada));
        assert_eq!(rel.itens[0].depois, EstadoOrdem::EmConciliacao);
    }
}

// --- ciclo -----------------------------------------------------------------------------------

#[test]
fn limite_de_taxa_interrompe_o_ciclo() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout)
        .programar(Comportamento::Timeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    // Saída: entradas no símbolo estão bloqueadas pela primeira (R16).
    let outra = pedido_de(decisao(11, LadoOrdem::Venda, Finalidade::Saida));
    emitir(&mut b, &f, "binance", &outra, t(0)).unwrap();
    f.limitar_consultas(1);
    let rel = ciclo(&mut b, &f, 60);
    assert!(rel.interrompido);
    assert_eq!(rel.itens.len(), 1);
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 1);
    let rel = ciclo(&mut b, &f, 90);
    assert!(!rel.interrompido);
    assert_eq!(rel.itens.len(), 2);
}

#[test]
fn outra_venue_e_estados_finais_ficam_de_fora() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    emitir(&mut b, &f, "outra-venue", &pedido(), t(0)).unwrap();
    f.programar(Comportamento::Timeout);
    let p = pedido_de(decisao(11, LadoOrdem::Compra, Finalidade::Entrada));
    emitir(&mut b, &f, "outra-venue", &p, t(0)).unwrap();
    assert!(ciclo(&mut b, &f, 60).itens.is_empty());
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 0);
    let rel = reconciliar(&mut b, &f, "outra-venue", &params(), t(60)).unwrap();
    assert_eq!(
        rel.itens.len(),
        1,
        "só a INCERTA; a PREENCHIDA não é consultada"
    );
}

#[test]
fn reconciliador_nunca_cria_nem_cancela() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout);
    emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
    let antes = f.chamadas(Metodo::CriarOrdem);
    for k in 1..=10 {
        ciclo(&mut b, &f, 31 * k);
    }
    assert_eq!(f.chamadas(Metodo::CriarOrdem), antes);
    assert_eq!(f.chamadas(Metodo::CancelarOrdem), 0);
}

/// Corretora que adultera a ordem devolvida pela consulta (resposta de outra ordem).
type Adulteracao = fn(&mut OrdemRemota);
struct Adulterada<'a>(&'a ExchangeFalsa, Adulteracao);

impl Exchange for Adulterada<'_> {
    fn criar_ordem(
        &self,
        p: &PedidoOrdem,
    ) -> Result<autotrade_exchange::RespostaOrdem, autotrade_exchange::ErroEnvio> {
        self.0.criar_ordem(p)
    }
    fn consultar_ordem_por_client_id(
        &self,
        s: &Simbolo,
        id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        Ok(self.0.consultar_ordem_por_client_id(s, id)?.map(|mut o| {
            (self.1)(&mut o);
            o
        }))
    }
    fn ordens_abertas(&self, s: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        self.0.ordens_abertas(s)
    }
    fn negocios(
        &self,
        s: &Simbolo,
        c: &Cursor,
    ) -> Result<Vec<autotrade_dominio::Fill>, ErroConsulta> {
        self.0.negocios(s, c)
    }
    fn saldos(&self) -> Result<Vec<autotrade_exchange::Saldo>, ErroConsulta> {
        self.0.saldos()
    }
    fn cancelar_ordem(
        &self,
        s: &Simbolo,
        id: &ClientOrderId,
    ) -> Result<autotrade_exchange::RespostaCancelamento, autotrade_exchange::ErroEnvio> {
        self.0.cancelar_ordem(s, id)
    }
    fn candles(
        &self,
        s: &Simbolo,
        tf: autotrade_dominio::config::Timeframe,
        n: usize,
    ) -> Result<Vec<autotrade_dominio::Candle>, ErroConsulta> {
        self.0.candles(s, tf, n)
    }
    fn regras_simbolo(
        &self,
        s: &Simbolo,
    ) -> Result<autotrade_exchange::RegrasSimbolo, ErroConsulta> {
        self.0.regras_simbolo(s)
    }

    fn preco(&self, s: &Simbolo) -> Result<autotrade_dominio::Decimal, ErroConsulta> {
        self.0.preco(s)
    }
}

#[test]
fn ordem_que_nao_e_desta_intencao_nao_e_prova() {
    let casos: [(&str, Adulteracao); 4] = [
        ("client id", |o| {
            o.client_order_id = ClientOrderId::novo("lat1-outra").unwrap()
        }),
        ("símbolo", |o| {
            o.simbolo = Simbolo::novo("ETH", "USDT").unwrap()
        }),
        ("mercado", |o| o.mercado = Mercado::Futuros),
        ("lado", |o| o.lado = LadoOrdem::Venda),
    ];
    for (nome, mudar) in casos {
        let mut b = Banco::em_memoria().unwrap();
        let f = falsa();
        f.programar(Comportamento::AceitarETimeout);
        emitir(&mut b, &f, "binance", &pedido(), t(0)).unwrap();
        let x = Adulterada(&f, mudar);
        let rel = reconciliar(&mut b, &x, "binance", &params(), t(60)).unwrap();
        assert_eq!(
            rel.itens[0].consulta,
            Some(ResultadoConsulta::Falhou),
            "{nome}"
        );
        assert_eq!(rel.itens[0].depois, EstadoOrdem::Incerta, "{nome}");
        assert_eq!(b.ordem(&did()).unwrap(), None, "{nome}");
        assert_eq!(b.total_fills().unwrap(), 0, "{nome}");
    }
}

#[test]
fn relogio_voltando_nao_consulta_em_envio() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    em_envio_apos_queda(&mut b, &f, true);
    // `agora` antes de `atualizada_em` (relógio ajustado para trás): trata como recente.
    let rel = ciclo(&mut b, &f, -100);
    assert_eq!(rel.itens[0].consulta, None);
    assert_eq!(rel.itens[0].depois, EstadoOrdem::EmEnvio);
    assert_eq!(f.chamadas(Metodo::ConsultarOrdem), 0);
}

// --- R15 e R16 -------------------------------------------------------------------------------

fn futuros(dec: Decisao) -> Decisao {
    Decisao {
        mercado: Mercado::Futuros,
        ..dec
    }
}

#[test]
fn entrada_bloqueada_com_anterior_incerta_saida_e_stop_seguem() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::Timeout);
    let primeira = pedido_de(futuros(decisao(10, LadoOrdem::Compra, Finalidade::Entrada)));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &primeira, t(0)).unwrap(),
        ResultadoEmissao::Incerta { .. }
    ));
    // Nova entrada no mesmo símbolo, em qualquer lado: bloqueada sem gravar nem enviar.
    for lado in [LadoOrdem::Compra, LadoOrdem::Venda] {
        let nova = pedido_de(futuros(decisao(11, lado, Finalidade::Entrada)));
        assert!(matches!(
            emitir(&mut b, &f, "binance", &nova, t(1)).unwrap(),
            ResultadoEmissao::Bloqueada { .. }
        ));
        assert_eq!(
            b.intencao(&decision_id(&nova.decisao).unwrap()).unwrap(),
            None
        );
    }
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
    // Saída e stop seguem.
    let mut saida = pedido_de(futuros(decisao(11, LadoOrdem::Venda, Finalidade::Saida)));
    saida.reduzir_apenas = true;
    assert!(matches!(
        emitir(&mut b, &f, "binance", &saida, t(2)).unwrap(),
        ResultadoEmissao::Aceita { .. }
    ));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &stop_futuros(), t(3)).unwrap(),
        ResultadoEmissao::Aceita {
            estado: EstadoOrdem::Aberta,
            ..
        }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 3);
    // O spot do mesmo par é outro mercado: livre.
    assert!(matches!(
        emitir(&mut b, &f, "binance", &pedido(), t(4)).unwrap(),
        ResultadoEmissao::Aceita { .. }
    ));
}

#[test]
fn entrada_bloqueada_com_anterior_em_envio() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    em_envio_apos_queda(&mut b, &f, false);
    let nova = pedido_de(decisao(11, LadoOrdem::Compra, Finalidade::Entrada));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &nova, t(1)).unwrap(),
        ResultadoEmissao::Bloqueada { .. }
    ));
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 0);
}

#[test]
fn expirada_no_envio_vai_direto_sem_bloquear() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarExpirada);
    assert_eq!(
        emitir(&mut b, &f, "binance", &com_reserva(pedido()), t(0)).unwrap(),
        ResultadoEmissao::Aceita {
            decision_id: did(),
            estado: EstadoOrdem::Expirada,
            fills_novos: 0
        }
    );
    assert_eq!(estado(&b, &did()), EstadoOrdem::Expirada);
    assert_eq!(
        reserva(&b, &did()),
        (d("500"), d("0"), "LIBERADA".to_owned())
    );
    assert!(b.consultas(&did()).unwrap().is_empty());
    assert!(
        !b.simbolo_bloqueado(
            "binance",
            Ambiente::Demo,
            "principal",
            Mercado::Spot,
            &btc()
        )
        .unwrap()
    );
    assert!(ciclo(&mut b, &f, 60).itens.is_empty());
    let nova = pedido_de(decisao(11, LadoOrdem::Compra, Finalidade::Entrada));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &nova, t(61)).unwrap(),
        ResultadoEmissao::Aceita { .. }
    ));
}

#[test]
fn expirada_achada_em_incerta_vai_direto() {
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    f.programar(Comportamento::AceitarETimeout);
    let p = stop_futuros();
    emitir(&mut b, &f, "binance", &p, t(0)).unwrap();
    let did = decision_id(&p.decisao).unwrap();
    f.forcar_estado(
        &btc(),
        &client_order_id(&did).unwrap(),
        EstadoRemoto::Expirada,
    )
    .unwrap();
    let rel = ciclo(&mut b, &f, 60);
    assert_eq!(rel.itens[0].caminho, vec![EstadoOrdem::Expirada]);
}

#[test]
fn retomada_de_entrada_preparada_respeita_o_bloqueio() {
    // A entrada A caiu em PREPARADA (nada foi à rede). Depois, a entrada B do mesmo símbolo
    // ficou INCERTA. Retomar A agora poderia dobrar a posição: fica bloqueada.
    let mut b = Banco::em_memoria().unwrap();
    let f = falsa();
    let a = pedido();
    let did_a = decision_id(&a.decisao).unwrap();
    let i = Intencao::nova(NovaIntencao {
        decision_id: did_a.clone(),
        client_order_id: client_order_id(&did_a).unwrap(),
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
    b.inserir_entrada("binance", &i, None).unwrap();
    f.programar(Comportamento::Timeout);
    let pb = pedido_de(decisao(11, LadoOrdem::Compra, Finalidade::Entrada));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &pb, t(1)).unwrap(),
        ResultadoEmissao::Incerta { .. }
    ));
    assert!(matches!(
        emitir(&mut b, &f, "binance", &a, t(2)).unwrap(),
        ResultadoEmissao::Bloqueada { .. }
    ));
    assert_eq!(estado(&b, &did_a), EstadoOrdem::Preparada);
    assert_eq!(f.chamadas(Metodo::CriarOrdem), 1);
}
