//! Travas de `autotrade real` e `autotrade paper` e comandos do operador, pelo binário (R7.D3).
//!
//! Nenhum teste chega à Binance: os endereços REST da configuração apontam para 127.0.0.1, as
//! variáveis `BINANCE_*` são removidas e a pasta de trabalho é temporária (sem `.env`). Os
//! testes que precisam passar das credenciais usam chaves falsas e param antes da rede.

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::str::FromStr;

use autotrade_armazenamento::Banco;
use autotrade_dominio::{
    Ambiente, ClientOrderId, DateTime, Decimal, DecisionId, EstadoOrdem, Intencao, LadoOrdem,
    Mercado, NovaIntencao, Simbolo, TipoOrdem, Utc,
};

struct Pasta(PathBuf);

impl Drop for Pasta {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pasta(nome: &str) -> Pasta {
    let p = std::env::temp_dir().join(format!("autotrade-vivo-{}-{nome}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    Pasta(p)
}

/// Config de teste: endereços locais (nunca a Binance) e o trecho dado.
fn config(p: &Path, trecho: &str) -> String {
    let caminho = p.join("autotrade.toml");
    std::fs::write(
        &caminho,
        format!(
            "{trecho}\n[binance]\nrest_producao = \"https://127.0.0.1:9\"\n\
             rest_demo = \"https://127.0.0.2:9\"\n"
        ),
    )
    .unwrap();
    caminho.display().to_string()
}

fn autotrade(p: &Path, args: &[&str], chaves: bool, entrada: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_autotrade"));
    c.current_dir(p)
        .args(args)
        .env_remove("BINANCE_API_KEY")
        .env_remove("BINANCE_API_SECRET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if chaves {
        c.env("BINANCE_API_KEY", "chave-falsa-de-teste")
            .env("BINANCE_API_SECRET", "segredo-falso-de-teste");
    }
    let mut filho = c.spawn().unwrap();
    {
        let mut stdin = filho.stdin.take().unwrap();
        let _ = stdin.write_all(entrada.as_bytes());
    }
    filho.wait_with_output().unwrap()
}

fn texto(o: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

const BLOQUEADO: &str = "Modo com DINHEIRO REAL bloqueado. Rode com --confirmo-dinheiro-real";
const PERGUNTA: &str = "Digite OPERAR para continuar";
const SEM_CHAVES: &str = "Chaves não encontradas.";

#[test]
fn real_bloqueado_sem_a_flag() {
    let p = pasta("sem-flag");
    let cfg = config(&p.0, "testnet = false");
    let o = autotrade(&p.0, &["--config", &cfg, "real"], true, "OPERAR\n");
    let (saida, erro) = texto(&o);
    assert!(!o.status.success());
    assert!(erro.contains(BLOQUEADO), "{erro}");
    assert!(!saida.contains(PERGUNTA), "não pergunta: {saida}");
    assert!(!p.0.join("estado").exists(), "nenhum banco aberto");
}

#[test]
fn real_com_a_flag_exige_digitar_operar() {
    for resposta in ["", "nao\n", "operar\n", "OPERAR JA\n"] {
        let p = pasta("resposta");
        let cfg = config(&p.0, "testnet = false");
        let o = autotrade(
            &p.0,
            &["--config", &cfg, "real", "--confirmo-dinheiro-real"],
            true,
            resposta,
        );
        let (saida, erro) = texto(&o);
        assert!(!o.status.success(), "{resposta:?}");
        assert!(saida.contains(PERGUNTA), "{resposta:?}: {saida}");
        assert!(erro.contains("Cancelado."), "{resposta:?}: {erro}");
        assert!(!p.0.join("estado").exists());
    }
}

#[test]
fn real_confirmado_sem_chaves_para_antes_da_rede() {
    let p = pasta("sem-chaves");
    let cfg = config(&p.0, "testnet = false");
    let o = autotrade(
        &p.0,
        &["--config", &cfg, "real", "--confirmo-dinheiro-real"],
        false,
        "OPERAR\n",
    );
    let (_, erro) = texto(&o);
    assert!(!o.status.success());
    assert!(erro.contains(SEM_CHAVES), "{erro}");
    assert!(!p.0.join("estado").exists());
}

#[test]
fn demo_e_o_padrao_e_nao_pergunta() {
    let p = pasta("demo");
    // Sem `testnet` no arquivo: o padrão é a conta demo.
    let cfg = config(&p.0, "");
    let o = autotrade(&p.0, &["--config", &cfg, "real"], false, "");
    let (saida, erro) = texto(&o);
    assert!(!o.status.success());
    assert!(!saida.contains(PERGUNTA), "{saida}");
    assert!(!erro.contains(BLOQUEADO), "{erro}");
    assert!(erro.contains(SEM_CHAVES), "{erro}");
}

#[test]
fn futuros_ao_vivo_e_recusado_antes_do_banco() {
    let p = pasta("futuros");
    let perfil = "[futuros.risco]\nrisco_por_operacao_pct = 0.5\nstop_loss_pct = 1.5\n\
                  max_alocacao_por_posicao_pct = 10\nmax_posicoes_abertas = 2\n\
                  perda_diaria_max_pct = 3\n";
    // sem [futuros.risco], o perfil recusa (o [risco] do spot não vale); com ele, o motor de
    // futuros ainda não existe (R8). Nos dois casos, antes de abrir banco.
    for (trecho, msg) in [
        ("mercado = \"futuros\"".to_owned(), "[futuros.risco]"),
        (format!("mercado = \"futuros\"\n{perfil}"), "R8"),
    ] {
        let cfg = config(&p.0, &trecho);
        for args in [
            vec!["--config", &cfg, "real"],
            vec!["--config", &cfg, "paper"],
        ] {
            let o = autotrade(&p.0, &args, true, "");
            let (_, erro) = texto(&o);
            assert!(!o.status.success(), "{args:?}");
            assert!(erro.contains(msg), "{args:?}: {erro}");
            assert!(!p.0.join("estado").exists(), "{args:?}");
        }
    }
    // A flag da linha de comando também vale.
    let cfg = config(&p.0, "");
    let o = autotrade(
        &p.0,
        &["--config", &cfg, "--mercado", "futuros", "paper"],
        false,
        "",
    );
    assert!(texto(&o).1.contains("[futuros.risco]"), "{}", texto(&o).1);
    let cfg = config(&p.0, perfil);
    let o = autotrade(
        &p.0,
        &["--config", &cfg, "--mercado", "futuros", "paper"],
        false,
        "",
    );
    assert!(texto(&o).1.contains("R8"), "{}", texto(&o).1);
    assert!(!p.0.join("estado").exists());
}

#[test]
fn banco_em_pasta_de_rede_e_recusado() {
    let p = pasta("rede");
    let cfg = config(&p.0, "");
    let o = autotrade(
        &p.0,
        &[
            "--config",
            &cfg,
            "real",
            "--banco",
            r"\\servidor\pasta\conta.db",
        ],
        true,
        "",
    );
    let (_, erro) = texto(&o);
    assert!(!o.status.success());
    assert!(erro.contains("pasta de rede"), "{erro}");
    let o = autotrade(
        &p.0,
        &[
            "--config",
            &cfg,
            "operador",
            "--banco",
            "//srv/p/conta.db",
            "pendentes",
        ],
        false,
        "",
    );
    assert!(texto(&o).1.contains("pasta de rede"));
}

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn t(seg: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(1_767_000_000 + seg, 0).unwrap()
}

fn did(s: &str) -> DecisionId {
    DecisionId::novo(s).unwrap()
}

fn em_conciliacao(b: &mut Banco, dd: &str, cid: &str) {
    let i = Intencao::nova(NovaIntencao {
        decision_id: did(dd),
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ambiente: Ambiente::Demo,
        conta: "principal".into(),
        mercado: Mercado::Spot,
        simbolo: Simbolo::novo("BTC", "USDT").unwrap(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("0.001"),
        reduzir_apenas: false,
        versao_politica: "1".into(),
        criada_em: t(0),
    })
    .unwrap();
    b.inserir_intencao("binance", &i, None).unwrap();
    b.iniciar_envio(&did(dd), t(1)).unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Incerta, t(2))
        .unwrap();
    b.transicionar(&did(dd), EstadoOrdem::EmConciliacao, t(3))
        .unwrap();
}

#[test]
fn operador_lista_e_rejeita_em_conciliacao() {
    let p = pasta("operador");
    let cfg = config(&p.0, "");
    let banco = p.0.join("conta.db");
    let banco_txt = banco.display().to_string();
    let base = [
        "--config",
        cfg.as_str(),
        "operador",
        "--banco",
        banco_txt.as_str(),
    ];
    let rodar = |extra: &[&str]| {
        let args: Vec<&str> = base.iter().copied().chain(extra.iter().copied()).collect();
        autotrade(&p.0, &args, false, "")
    };

    // Banco que não existe não é criado pelo operador.
    let o = rodar(&["pendentes"]);
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("não existe"));
    assert!(!banco.exists());

    {
        let mut b = Banco::abrir(&banco).unwrap();
        em_conciliacao(&mut b, "d1", "c1");
        em_conciliacao(&mut b, "d2", "c2");
    }
    let o = rodar(&["pendentes"]);
    let (saida, _) = texto(&o);
    assert!(o.status.success());
    assert_eq!(saida.lines().count(), 2, "{saida}");
    assert!(
        saida.lines().any(|l| l.starts_with("d1 | binance |")),
        "{saida}"
    );
    assert!(
        saida.contains("BTCUSDT") || saida.contains("BTC/USDT"),
        "{saida}"
    );

    // Sem autor ou motivo: o clap recusa; com texto vazio: o banco recusa.
    let o = rodar(&["rejeitar", "--decision-id", "d1", "--autor", "dono"]);
    assert!(!o.status.success());
    let o = rodar(&[
        "rejeitar",
        "--decision-id",
        "d1",
        "--autor",
        "dono",
        "--motivo",
        " ",
    ]);
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("autor ou motivo"), "{}", texto(&o).1);

    let o = rodar(&[
        "rejeitar",
        "--decision-id",
        "d1",
        "--autor",
        "dono",
        "--motivo",
        "conferido no site: ordem não existe",
    ]);
    assert!(o.status.success(), "{}", texto(&o).1);
    // De novo: já não está em EM_CONCILIACAO.
    let o = rodar(&[
        "rejeitar",
        "--decision-id",
        "d1",
        "--autor",
        "dono",
        "--motivo",
        "x",
    ]);
    assert!(!o.status.success());
    let o = rodar(&[
        "rejeitar",
        "--decision-id",
        "d9",
        "--autor",
        "dono",
        "--motivo",
        "x",
    ]);
    assert!(!o.status.success());

    let b = Banco::abrir(&banco).unwrap();
    let estado = |x: &str| {
        b.intencoes_nos_estados(&[EstadoOrdem::Rejeitada, EstadoOrdem::EmConciliacao])
            .unwrap()
            .into_iter()
            .find(|g| g.intencao.decision_id() == &did(x))
            .unwrap()
            .intencao
            .estado()
    };
    assert_eq!(estado("d1"), EstadoOrdem::Rejeitada);
    assert_eq!(estado("d2"), EstadoOrdem::EmConciliacao);
    let c = b.comandos_operador(&did("d1")).unwrap();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].autor, "dono");
    assert_eq!(c[0].motivo, "conferido no site: ordem não existe");
    drop(b);

    let o = rodar(&["pendentes"]);
    let (saida, _) = texto(&o);
    assert_eq!(saida.lines().count(), 1, "{saida}");
    assert!(saida.starts_with("d2 |"));
}

const PAPER_SPOT: &str = r#"{
  "posicoes": {
    "BTC/USDT": {
      "simbolo": "BTC/USDT",
      "lado": 1,
      "qtd": 0.5,
      "entrada": 100.0,
      "stop": 90.0,
      "alvo": null,
      "aberta_em": "2026-12-29T08:00:00+00:00"
    }
  },
  "dia": "2026-12-29",
  "capital_inicio_dia": 1000.0,
  "ultimo_candle": {},
  "caixa": 1003.5
}"#;

#[test]
fn paper_importa_o_estado_do_python_uma_vez() {
    let p = pasta("importa");
    let cfg = config(&p.0, "pares = [\"BTC/USDT\"]");
    let estado = p.0.join("estado");
    std::fs::create_dir_all(&estado).unwrap();
    std::fs::write(estado.join("paper_spot.json"), PAPER_SPOT).unwrap();
    std::fs::write(estado.join("paper_futuros.json"), "{}").unwrap();
    let args = ["--config", cfg.as_str(), "paper", "--ciclos", "1"];

    let o = autotrade(&p.0, &args, false, "");
    let (saida, erro) = texto(&o);
    assert!(o.status.success(), "{saida}\n{erro}");
    assert!(
        saida.contains("Importadas do Python") && saida.contains("1 posições"),
        "{saida}"
    );
    assert!(
        saida.contains("paper_futuros.json não foi importado"),
        "{saida}"
    );
    let b = Banco::abrir(&estado.join("paper.db")).unwrap();
    let pos = b
        .posicoes_abertas("paper", Ambiente::Demo, "paper", Mercado::Spot)
        .unwrap();
    assert_eq!(pos.len(), 1);
    assert_eq!(pos[0].qtd, d("0.5"));
    // o caixa do Python vira saldo: 1003.5 − 0.5 × 100
    let s =
        autotrade_motor::saldos_do_razao(&b, Ambiente::Demo, "paper", "USDT", d("1000")).unwrap();
    assert_eq!(s.get("USDT"), Some(&d("953.5")));
    assert_eq!(s.get("BTC"), Some(&d("0.5")));
    drop(b);

    // reinício: não importa de novo
    let o = autotrade(&p.0, &args, false, "");
    let (saida, _) = texto(&o);
    assert!(o.status.success());
    assert!(saida.contains("já importado"), "{saida}");

    // o Python rodou de novo: o robô não sobe, e o arquivo continua como está
    let mudado = PAPER_SPOT.replace("0.5", "0.6");
    std::fs::write(estado.join("paper_spot.json"), &mudado).unwrap();
    let o = autotrade(&p.0, &args, false, "");
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("mudou"), "{}", texto(&o).1);
    assert_eq!(
        std::fs::read_to_string(estado.join("paper_spot.json")).unwrap(),
        mudado
    );
}

#[test]
fn real_demo_le_o_demo_spot_antes_da_rede() {
    let p = pasta("importa-demo");
    let cfg = config(&p.0, "");
    let estado = p.0.join("python");
    std::fs::create_dir_all(&estado).unwrap();
    // arquivo inválido: a importação falha antes de qualquer chamada de rede
    std::fs::write(
        estado.join("demo_spot.json"),
        PAPER_SPOT.replace(r#""lado": 1"#, r#""lado": -1"#),
    )
    .unwrap();
    let pasta_txt = estado.display().to_string();
    let o = autotrade(
        &p.0,
        &["--config", &cfg, "real", "--estado-python", &pasta_txt],
        true,
        "",
    );
    let (_, erro) = texto(&o);
    assert!(!o.status.success());
    assert!(
        erro.contains("demo_spot.json") && erro.contains("lado -1"),
        "{erro}"
    );
}

/// Servidor TCP local que só conta as conexões: o TLS falha, mas o `accept` acontece e mostra
/// qual endereço o binário procurou. A mensagem de erro não é usada (ela não mostra a URL).
struct Escuta {
    url: String,
    conexoes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

fn escutar() -> Escuta {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let porta = l.local_addr().unwrap().port();
    let conexoes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = conexoes.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // Fecha na hora: o cliente recebe EOF no handshake e desiste.
            drop(s);
        }
    });
    Escuta {
        url: format!("https://127.0.0.1:{porta}"),
        conexoes,
    }
}

fn contagem(e: &Escuta) -> usize {
    e.conexoes.load(std::sync::atomic::Ordering::SeqCst)
}

/// Roda o binário com `rest_demo` e `rest_producao` em dois servidores locais e devolve
/// quantas conexões cada um recebeu (demo, produção).
fn quem_recebe(nome: &str, trecho: &str, args: &[&str], entrada: &str) -> (usize, usize) {
    let p = pasta(nome);
    let (demo, prod) = (escutar(), escutar());
    let caminho = p.0.join("autotrade.toml");
    std::fs::write(
        &caminho,
        format!(
            "pares = [\"BTC/USDT\"]\n{trecho}\n[binance]\nrest_producao = \"{}\"\n\
             rest_demo = \"{}\"\n",
            prod.url, demo.url
        ),
    )
    .unwrap();
    let cfg = caminho.display().to_string();
    let mut todos = vec!["--config", cfg.as_str()];
    todos.extend_from_slice(args);
    todos.extend_from_slice(&["--ciclos", "1"]);
    let o = autotrade(&p.0, &todos, true, entrada);
    let (saida, erro) = texto(&o);
    assert!(o.status.success(), "{nome}: {saida}\n{erro}");
    (contagem(&demo), contagem(&prod))
}

#[test]
fn real_com_testnet_fala_so_com_a_demo() {
    let (demo, prod) = quem_recebe("rede-demo", "", &["real"], "");
    assert!(demo > 0, "a demo não foi procurada");
    assert_eq!(prod, 0, "testnet = true chegou ao endereço de produção");
}

#[test]
fn real_confirmado_fala_so_com_a_producao() {
    let (demo, prod) = quem_recebe(
        "rede-producao",
        "testnet = false",
        &["real", "--confirmo-dinheiro-real"],
        "OPERAR\n",
    );
    assert!(prod > 0, "a produção não foi procurada");
    assert_eq!(demo, 0);
}

#[test]
fn paper_le_so_da_producao() {
    let (demo, prod) = quem_recebe("rede-paper", "", &["paper"], "");
    assert!(prod > 0, "o paper não leu os dados de produção");
    assert_eq!(demo, 0, "o paper procurou a demo");
}

/// Posição do robô de 2 BTC (orçamento 60) na conta dada, e uma venda manual de 0,5 depois.
fn posicao_com_venda_manual(b: &mut Banco, conta: &str, dd: &str, cid: &str) {
    let i = Intencao::nova(NovaIntencao {
        decision_id: did(dd),
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        ambiente: Ambiente::Demo,
        conta: conta.into(),
        mercado: Mercado::Spot,
        simbolo: Simbolo::novo("BTC", "USDT").unwrap(),
        lado: LadoOrdem::Compra,
        tipo: TipoOrdem::Mercado,
        qtd: d("2"),
        reduzir_apenas: false,
        versao_politica: "1".into(),
        criada_em: t(0),
    })
    .unwrap();
    b.inserir_entrada(
        "binance",
        &i,
        Some(&autotrade_armazenamento::NovaReserva {
            ativo: "USDT".into(),
            valor: d("60"),
        }),
    )
    .unwrap();
    b.iniciar_envio(&did(dd), t(1)).unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Aberta, t(2)).unwrap();
    let fill = |cid: &str, id: &str, lado, qtd: &str, em| autotrade_dominio::Fill {
        venue: "binance".into(),
        ambiente: Ambiente::Demo,
        conta: conta.into(),
        mercado: Mercado::Spot,
        simbolo: Simbolo::novo("BTC", "USDT").unwrap(),
        id_negocio: id.into(),
        id_ordem: format!("o-{id}"),
        client_order_id: ClientOrderId::novo(cid).unwrap(),
        lado,
        qtd: d(qtd),
        preco: d("30"),
        comissao: Decimal::ZERO,
        ativo_comissao: "USDT".into(),
        pnl_realizado: Decimal::ZERO,
        em: t(em),
    };
    b.registrar_fill(&fill(cid, &format!("{cid}-e"), LadoOrdem::Compra, "2", 3))
        .unwrap();
    b.transicionar(&did(dd), EstadoOrdem::Preenchida, t(4))
        .unwrap();
    b.registrar_fill(&fill(
        "web_manual1",
        &format!("{cid}-m1"),
        LadoOrdem::Venda,
        "0.5",
        10,
    ))
    .unwrap();
}

#[test]
fn operador_lista_e_libera_venda_manual() {
    let p = pasta("liberar");
    let cfg = config(&p.0, "");
    let banco = p.0.join("conta.db");
    let banco_txt = banco.display().to_string();
    let base = [
        "--config",
        cfg.as_str(),
        "operador",
        "--banco",
        banco_txt.as_str(),
    ];
    let rodar = |extra: &[&str]| {
        let args: Vec<&str> = base.iter().copied().chain(extra.iter().copied()).collect();
        autotrade(&p.0, &args, false, "")
    };
    let liberar = |qtd: &str, extra: &[&str]| {
        let mut a = vec![
            "liberar",
            "--simbolo",
            "BTC/USDT",
            "--qtd",
            qtd,
            "--autor",
            "dono",
            "--motivo",
            "vendi no app",
        ];
        a.extend_from_slice(extra);
        rodar(&a)
    };
    {
        let mut b = Banco::abrir(&banco).unwrap();
        posicao_com_venda_manual(&mut b, "principal", "d1", "c1");
        posicao_com_venda_manual(&mut b, "outra", "d2", "c2");
    }
    let o = rodar(&["vendas-manuais"]);
    let (saida, erro) = texto(&o);
    assert!(o.status.success(), "{erro}");
    assert_eq!(saida.lines().count(), 2, "{saida}");
    let l = saida.lines().find(|l| l.contains("| principal |")).unwrap();
    assert!(l.contains("BTC/USDT | posição do robô 2"), "{l}");
    assert!(l.contains("não liberado 0.5 | negócios c1-m1 (0.5)"), "{l}");

    // duas contas: precisa escolher
    let o = liberar("0.5", &[]);
    assert!(!o.status.success());
    assert!(
        texto(&o).1.contains("escolha com --venue"),
        "{}",
        texto(&o).1
    );
    let o = liberar("0.5", &["--ambiente", "producao"]);
    assert!(!o.status.success());
    assert!(texto(&o).1.contains("nenhuma conta"), "{}", texto(&o).1);
    // entradas inválidas
    for (simbolo, qtd, msg) in [
        ("BTCUSDT", "0.5", "símbolo inválido"),
        ("BTC/USDT", "meio", "quantidade inválida"),
    ] {
        let o = rodar(&[
            "liberar",
            "--simbolo",
            simbolo,
            "--qtd",
            qtd,
            "--autor",
            "dono",
            "--motivo",
            "x",
            "--conta",
            "principal",
        ]);
        assert!(!o.status.success());
        assert!(texto(&o).1.contains(msg), "{}", texto(&o).1);
    }
    // mais que o vendido à mão
    let o = liberar("0.6", &["--conta", "principal"]);
    assert!(!o.status.success());
    assert!(
        texto(&o).1.contains("liberação recusada"),
        "{}",
        texto(&o).1
    );

    let o = liberar("0.5", &["--conta", "principal"]);
    let (saida, erro) = texto(&o);
    assert!(o.status.success(), "{erro}");
    assert!(
        saida.contains("binance/DEMO/principal BTC/USDT: 0.5 liberado")
            || saida.contains("/principal BTC/USDT: 0.5 liberado"),
        "{saida}"
    );
    assert!(saida.contains("orçamento devolvido 15"), "{saida}");
    assert!(saida.contains("provas c1-m1 (0.5)"), "{saida}");

    let o = rodar(&["vendas-manuais"]);
    let (saida, _) = texto(&o);
    assert_eq!(saida.lines().count(), 1, "{saida}");
    assert!(saida.contains("| outra |"), "{saida}");

    let b = Banco::abrir(&banco).unwrap();
    let p1 = b
        .posicoes_abertas("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap();
    assert_eq!(p1[0].qtd, d("1.5"));
    let l = b
        .liberacoes("binance", Ambiente::Demo, "principal", Mercado::Spot)
        .unwrap();
    assert_eq!((l.len(), l[0].autor.as_str()), (1, "dono"));
    assert!(
        b.liberacoes("binance", Ambiente::Demo, "outra", Mercado::Spot)
            .unwrap()
            .is_empty()
    );
}
