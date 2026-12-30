//! `autotrade paper`, `autotrade real` e `autotrade operador` (R7.D3).
//!
//! As travas do modo real são as de `referencia/python/main.py` (`cmd_real`), na mesma ordem:
//!
//! 1. `testnet = true` (padrão) usa a conta **demo**, sem pergunta.
//! 2. `testnet = false` sem `--confirmo-dinheiro-real`: bloqueado.
//! 3. Com a flag: é preciso digitar `OPERAR`; qualquer outra resposta (ou entrada fechada)
//!    cancela.
//! 4. Sem chaves (`BINANCE_API_KEY`/`BINANCE_API_SECRET` no ambiente ou no `.env` da pasta
//!    atual): erro, antes de qualquer chamada de rede.
//!
//! Só depois disso o banco é aberto e travado (um processo por banco, SPEC-003 R16) e a rede é
//! usada. O `paper` usa só dados públicos (nenhuma chave é lida) e simula as ordens com a
//! [`CorretoraPaper`]; o saldo vem do razão gravado no banco, então sobrevive a um reinício.

use std::fs::{self, File, TryLockError};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use autotrade_armazenamento::{Banco, ComandoOperador};
use autotrade_binance::ClienteBinance;
use autotrade_dominio::config::{Config, Perfil};
use autotrade_dominio::{
    Ambiente, Credenciais, Decimal, DecisionId, EstadoOrdem, Mercado, Simbolo, Utc,
};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::Exchange;
use autotrade_motor::{
    ConfigRobo, CorretoraPaper, DestinoImportacao, Evento, ParametrosPaper,
    ParametrosReconciliacao, RelatorioCiclo, RelatorioImportacao, Robo, VENUE_PAPER,
    importar_estado_python, saldos_do_razao,
};
use autotrade_risco::{LimitesVenue, PoliticaRisco};

pub const MSG_BLOQUEADO: &str = "Modo com DINHEIRO REAL bloqueado. Rode com \
     --confirmo-dinheiro-real (ou use testnet = true no config/autotrade.toml para a conta demo).";
pub const PERGUNTA_OPERAR: &str =
    "ATENÇÃO: ordens reais serão enviadas à Binance. Digite OPERAR para continuar: ";
pub const MSG_CANCELADO: &str = "Cancelado.";
pub const MSG_SEM_CHAVES: &str = "Chaves não encontradas. Copie .env.example para .env e \
     preencha BINANCE_API_KEY e BINANCE_API_SECRET.";

/// As travas do modo real. `perguntar` só é chamada com dinheiro real e a flag dada; recebe a
/// pergunta e devolve a linha digitada.
pub fn trava_real(
    testnet: bool,
    confirmo_dinheiro_real: bool,
    perguntar: impl FnOnce(&str) -> std::io::Result<String>,
) -> Result<Ambiente> {
    if testnet {
        return Ok(Ambiente::Demo);
    }
    if !confirmo_dinheiro_real {
        bail!(MSG_BLOQUEADO);
    }
    // Entrada fechada ou ilegível = não digitou OPERAR.
    let resposta = perguntar(PERGUNTA_OPERAR).unwrap_or_default();
    if resposta.trim() != "OPERAR" {
        bail!(MSG_CANCELADO);
    }
    Ok(Ambiente::Producao)
}

/// Pergunta no terminal e lê uma linha da entrada padrão.
pub fn perguntar_no_terminal(pergunta: &str) -> std::io::Result<String> {
    use std::io::Write;
    let mut saida = std::io::stdout();
    saida.write_all(pergunta.as_bytes())?;
    saida.flush()?;
    let mut linha = String::new();
    std::io::stdin().lock().read_line(&mut linha)?;
    Ok(linha)
}

/// Credenciais do ambiente ou do texto do `.env`, sem nunca mostrá-las.
pub fn credenciais(texto_dotenv: Option<&str>) -> Result<Credenciais> {
    Credenciais::de_ambiente_e_dotenv(|k| std::env::var(k).ok(), texto_dotenv)
        .context(MSG_SEM_CHAVES)
}

/// Banco aberto com a trava do processo. Enquanto existir, outro `autotrade` não abre o mesmo
/// banco para operar (SPEC-003 R16: a exclusão mútua por símbolo vale por banco).
pub struct BancoTravado {
    pub banco: Banco,
    _trava: File,
}

/// Caminho de rede (UNC) recusado: SQLite em WAL não é seguro em pasta compartilhada. Uma
/// unidade de rede mapeada com letra (ex.: `J:`) não é detectável aqui sem a API do Windows:
/// a regra vale para ela também (ver a entrega R7.D3).
pub fn conferir_caminho_local(caminho: &Path) -> Result<()> {
    let texto = caminho.to_string_lossy();
    let unc = texto.starts_with(r"\\") || texto.starts_with("//");
    let longo_local = texto.starts_with(r"\\?\") && !texto.starts_with(r"\\?\UNC\");
    if unc && !longo_local {
        bail!(
            "o banco {} está numa pasta de rede; use um disco local (SQLite em WAL não é seguro \
             em compartilhamento)",
            caminho.display()
        );
    }
    Ok(())
}

pub fn abrir_travado(caminho: &Path) -> Result<BancoTravado> {
    conferir_caminho_local(caminho)?;
    if let Some(pasta) = caminho.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(pasta)
            .with_context(|| format!("não foi possível criar {}", pasta.display()))?;
    }
    let mut nome = caminho.as_os_str().to_owned();
    nome.push(".trava");
    let trava_em = PathBuf::from(nome);
    let trava = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&trava_em)
        .with_context(|| format!("não foi possível abrir {}", trava_em.display()))?;
    match trava.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => bail!(
            "outro processo do autotrade já usa o banco {}; só um processo por banco",
            caminho.display()
        ),
        Err(TryLockError::Error(e)) => {
            return Err(e)
                .with_context(|| format!("não foi possível travar {}", trava_em.display()));
        }
    }
    let banco = Banco::abrir(caminho)
        .with_context(|| format!("não foi possível abrir o banco {}", caminho.display()))?;
    Ok(BancoTravado {
        banco,
        _trava: trava,
    })
}

/// Versão da política: FNV-1a do risco e do orçamento do perfil (no spot, `[risco]` e
/// `[orcamento]`, como antes; em futuros, `[futuros.risco]`, `[futuros.orcamento]` e a
/// alavancagem), para a auditoria distinguir as aprovações dadas com limites diferentes.
pub fn versao_politica(p: &Perfil<'_>) -> u32 {
    let texto = match p.mercado {
        Mercado::Spot => format!("{:?}|{:?}", p.risco, p.orcamento),
        Mercado::Futuros => format!("futuros|{:?}|{:?}|{}", p.risco, p.orcamento, p.alavancagem),
    };
    let mut h: u32 = 0x811c_9dc5;
    for b in texto.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Configuração do laço para a `venue`, com o perfil do mercado (R8.D1). Só spot: o motor de
/// futuros chega nos próximos deltas da R8 (o perfil de futuros já é conferido).
pub fn config_robo(
    cfg: &Config,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    pares: Vec<Simbolo>,
) -> Result<ConfigRobo> {
    let perfil = cfg.perfil_ao_vivo()?;
    if perfil.mercado != Mercado::Spot {
        bail!(
            "o motor de futuros ao vivo ainda não está pronto (R8); use mercado = \"spot\" \
             (ou --mercado spot)"
        );
    }
    let mut limites = LimitesVenue::da_config(perfil.risco)?;
    for (ativo, valor) in perfil.orcamento {
        limites = limites.com_orcamento(ativo.clone(), *valor)?;
    }
    let r = &cfg.reconciliacao;
    let prazo = r.prazo_preparada_s.unwrap_or(cfg.timeframe.segundos());
    Ok(ConfigRobo {
        venue: venue.to_owned(),
        ambiente,
        conta: conta.to_owned(),
        pares,
        moeda_cotacao: cfg.moeda_cotacao.clone(),
        timeframe: cfg.timeframe,
        estrategia: EmaCross::de_config(&cfg.estrategia)?,
        // Futuros ao vivo continuam recusados na CLI (R8.D4).
        mercado: Mercado::Spot,
        alavancagem: 1,
        risco: perfil.risco.clone(),
        politica: PoliticaRisco::nova(versao_politica(&perfil)).com_venue(venue, limites),
        reconciliacao: ParametrosReconciliacao {
            consultas_inconclusivas: r.consultas_inconclusivas,
            intervalo_entre_consultas: Duration::from_secs(u64::from(
                r.intervalo_entre_consultas_s,
            )),
            espera_em_envio: Duration::from_secs(u64::from(r.espera_em_envio_s)),
        },
        prazo_preparada: chrono::Duration::seconds(i64::from(prazo)),
    })
}

/// Aviso quando não há orçamento para a moeda de cotação: o robô roda, faz saídas e stops, mas
/// não abre entradas (P2: limite obrigatório faltando bloqueia o aumento de exposição).
pub fn aviso_orcamento(cfg: &Config) -> Option<String> {
    let p = cfg.perfil_ao_vivo().ok()?;
    let secao = match p.mercado {
        Mercado::Spot => "[orcamento]",
        Mercado::Futuros => "[futuros.orcamento]",
    };
    (!p.orcamento.contains_key(&cfg.moeda_cotacao)).then(|| {
        format!(
            "AVISO: sem {secao} para {}; o robô não abrirá entradas (só saídas e stops). \
             O valor é decisão do dono.",
            cfg.moeda_cotacao
        )
    })
}

/// Importa `<pasta>/<modo>_spot.json` do robô Python, se existir (R7.D4). Devolve as linhas
/// para mostrar. Futuros do Python ficam para a R8 (só aviso; o arquivo não é lido).
pub fn importar_python(
    banco: &mut Banco,
    pasta: &Path,
    modo: &str,
    destino: &DestinoImportacao,
) -> Result<Vec<String>> {
    let mut linhas = Vec::new();
    let futuros = pasta.join(format!("{modo}_futuros.json"));
    if futuros.exists() {
        linhas.push(format!(
            "AVISO: {} não foi importado: futuros ao vivo chegam na R8",
            futuros.display()
        ));
    }
    let arquivo = pasta.join(format!("{modo}_spot.json"));
    match importar_estado_python(banco, &arquivo, destino, Utc::now())? {
        RelatorioImportacao::SemArquivo => {}
        RelatorioImportacao::Importada { posicoes } => {
            let nomes: Vec<String> = posicoes.iter().map(ToString::to_string).collect();
            linhas.push(format!(
                "Importadas do Python ({}): {} posições{}{}",
                arquivo.display(),
                nomes.len(),
                if nomes.is_empty() { "" } else { ": " },
                nomes.join(", ")
            ));
        }
        RelatorioImportacao::JaImportada { em } => linhas.push(format!(
            "{} já importado em {}; não é lido de novo",
            arquivo.display(),
            em.to_rfc3339()
        )),
    }
    Ok(linhas)
}

/// Cliente de dados do `paper`: `rest_producao`, só dados públicos, **sem credenciais**. As
/// ordens do paper são simuladas; nada assinado sai daqui.
pub fn cliente_dados_paper(cfg: &Config) -> Result<ClienteBinance> {
    Ok(ClienteBinance::para_ambiente(
        &cfg.binance,
        Ambiente::Producao,
    )?)
}

/// Cliente assinado do `real`, no ambiente que as travas devolveram ([`trava_real`]): demo fala
/// só com `rest_demo`; produção, só com `rest_producao`. É a própria trava: o ambiente nunca vem
/// de outro lugar.
pub fn cliente_real(
    cfg: &Config,
    ambiente: Ambiente,
    cred: Credenciais,
    conta: &str,
) -> Result<ClienteBinance> {
    Ok(ClienteBinance::para_ambiente(&cfg.binance, ambiente)?.com_credenciais(cred, conta))
}

/// A corretora simulada do `paper`, com o saldo do razão já gravado neste banco.
pub fn corretora_paper<D: Exchange>(
    cfg: &Config,
    banco: &Banco,
    dados: D,
    conta: &str,
) -> Result<CorretoraPaper<D>> {
    let saldos = saldos_do_razao(
        banco,
        Ambiente::Demo,
        conta,
        &cfg.moeda_cotacao,
        cfg.paper.capital_inicial,
    )?;
    Ok(CorretoraPaper::nova(
        dados,
        ParametrosPaper {
            ambiente: Ambiente::Demo,
            conta: conta.to_owned(),
            taxa_pct: cfg.custos.taxa_spot_pct,
            slippage_pct: cfg.custos.slippage_pct,
        },
        saldos,
    )?)
}

/// Uma linha por evento do ciclo (nada de chave, assinatura ou cabeçalho).
fn valores_fill(f: &autotrade_armazenamento::ValoresFill) -> String {
    let pnl = if f.pnl_realizado.is_zero() {
        String::new()
    } else {
        format!(", PnL realizado {}", f.pnl_realizado)
    };
    format!(
        "{:?} {} a {}, comissão {} {}{pnl}, ordem {}",
        f.lado, f.qtd, f.preco, f.comissao, f.ativo_comissao, f.client_order_id
    )
}

pub fn resumo_ciclo(rel: &RelatorioCiclo) -> Vec<String> {
    let mut v = Vec::new();
    let r = &rel.reconciliacao;
    if !r.itens.is_empty() || r.fills_novos > 0 || r.interrompido {
        v.push(format!(
            "reconciliação: {} intenções, {} fills novos{}",
            r.itens.len(),
            r.fills_novos,
            if r.interrompido {
                ", interrompida por limite de taxa"
            } else {
                ""
            }
        ));
    }
    let a = &rel.acompanhamento;
    if !a.itens.is_empty() || a.fills_novos > 0 || a.interrompido {
        v.push(format!(
            "acompanhamento: {} ordens, {} fills novos{}",
            a.itens.len(),
            a.fills_novos,
            if a.interrompido {
                ", interrompido por limite de taxa"
            } else {
                ""
            }
        ));
    }
    for d in &rel.descartadas {
        v.push(format!("PREPARADA descartada: {}", d.como_str()));
    }
    let n = &rel.negocios;
    if n.fills_novos > 0 || !n.falhas.is_empty() {
        v.push(format!(
            "negócios: {} fills novos{}",
            n.fills_novos,
            if n.interrompido {
                ", interrompida por limite de taxa"
            } else {
                ""
            }
        ));
    }
    for (s, erro) in &n.falhas {
        v.push(format!(
            "{s}: leitura falhou, fica para o próximo ciclo: {erro}"
        ));
    }
    for o in &n.ordens_manuais {
        v.push(format!(
            "ALERTA: ordem aberta fora do robô em {}: {:?} {} {} a {} (ordem {}); ela bloqueia \
             saldo e pode fazer a venda do robô ser recusada; o robô não mexe nela",
            o.simbolo,
            o.lado,
            o.tipo,
            o.qtd - o.qtd_executada,
            o.preco
                .map_or_else(|| "mercado".to_owned(), |p| p.to_string()),
            o.client_order_id
        ));
    }
    for (s, livre) in &rel.vendas_manuais {
        v.push(format!(
            "AVISO: {s} tem {livre} vendido fora do robô e não liberado; a posição do robô ainda \
             o conta. Confira e use `autotrade operador liberar`"
        ));
    }
    for d in &rel.divergencias {
        v.push(format!(
            "ALERTA: negócio {} de {} repetido com valores diferentes (gravado {}; recebido {}); vale o gravado",
            d.id_negocio,
            d.simbolo,
            valores_fill(&d.gravado),
            valores_fill(&d.recebido)
        ));
    }
    for (s, a) in &rel.alertas {
        v.push(format!("ALERTA: {s}: {a}"));
    }
    if rel.fundings_novos > 0 {
        v.push(format!("funding: {} pagamentos novos", rel.fundings_novos));
    }
    for (recebido, gravado) in &rel.fundings_divergentes {
        v.push(format!(
            "ALERTA: funding {} de {} repetido com valores diferentes (gravado {} {} em {}; \
             recebido {} {} em {}); vale o gravado",
            gravado.id_externo,
            gravado.simbolo,
            gravado.valor,
            gravado.ativo,
            gravado.em,
            recebido.valor,
            recebido.ativo,
            recebido.em
        ));
    }
    for e in &rel.eventos {
        v.push(match e {
            Evento::Saida {
                simbolo,
                motivo,
                preco,
                qtd,
                resultado,
            } => format!("{simbolo}: saída ({motivo:?}) {qtd} a {preco}: {resultado:?}"),
            Evento::Entrada {
                simbolo,
                preco,
                qtd,
                protecao,
                resultado,
            } => format!(
                "{simbolo}: entrada {qtd} a {preco}, stop {}{}: {resultado:?}",
                protecao.stop,
                protecao
                    .alvo
                    .map(|a| format!(", alvo {a}"))
                    .unwrap_or_default()
            ),
            Evento::Ignorado { simbolo, motivo } => format!("{simbolo}: {motivo}"),
            Evento::StopCorretora {
                simbolo,
                qtd,
                disparo,
                resultado,
            } => format!("{simbolo}: stop na corretora {qtd} a {disparo}: {resultado:?}"),
            Evento::CancelamentoStop { simbolo, resultado } => {
                format!("{simbolo}: cancelamento do stop na corretora: {resultado:?}")
            }
        });
    }
    v
}

/// Roda `ciclos` ciclos (ou para sempre), com `intervalo` entre eles. Erro num ciclo é mostrado
/// e o laço segue, como em `robo.py`: o ciclo é idempotente (mesmo candle, mesmos ids).
pub fn rodar(robo: &mut Robo<'_>, ciclos: Option<u64>, intervalo: Duration) {
    let mut feitos: u64 = 0;
    loop {
        match robo.ciclo(Utc::now()) {
            Ok(rel) => {
                for l in resumo_ciclo(&rel) {
                    println!("{l}");
                }
            }
            Err(e) => eprintln!("erro no ciclo: {e}"),
        }
        feitos += 1;
        if ciclos.is_some_and(|n| feitos >= n) {
            break;
        }
        std::thread::sleep(intervalo);
    }
}

pub struct OpcoesVivo {
    pub banco: Option<PathBuf>,
    pub conta: String,
    pub ciclos: Option<u64>,
    /// Pasta com o `estado/*.json` do robô Python.
    pub estado_python: PathBuf,
}

pub fn paper(cfg: &Config, o: &OpcoesVivo) -> Result<()> {
    let caminho = o
        .banco
        .clone()
        .unwrap_or_else(|| PathBuf::from("estado/paper.db"));
    // Mercado e parâmetros conferidos antes do banco e da rede.
    config_robo(cfg, VENUE_PAPER, Ambiente::Demo, &o.conta, Vec::new())?;
    let mut b = abrir_travado(&caminho)?;
    let destino = DestinoImportacao {
        venue: VENUE_PAPER.to_owned(),
        ambiente: Ambiente::Demo,
        conta: o.conta.clone(),
        moeda_cotacao: cfg.moeda_cotacao.clone(),
        capital_inicial_paper: Some(cfg.paper.capital_inicial),
    };
    for l in importar_python(&mut b.banco, &o.estado_python, "paper", &destino)? {
        println!("{l}");
    }
    let dados = cliente_dados_paper(cfg)?;
    let pares = dados.selecionar_pares(
        &cfg.pares,
        &cfg.moeda_cotacao,
        usize::try_from(cfg.auto_top_n)?,
    )?;
    let corretora = corretora_paper(cfg, &b.banco, dados, &o.conta)?;
    let config = config_robo(cfg, VENUE_PAPER, Ambiente::Demo, &o.conta, pares)?;
    if let Some(a) = aviso_orcamento(cfg) {
        eprintln!("{a}");
    }
    println!(
        "Paper (dinheiro fictício) | {} pares | banco {}",
        config.pares.len(),
        caminho.display()
    );
    let mut robo = Robo::novo(config, &mut b.banco, &corretora)?;
    rodar(
        &mut robo,
        o.ciclos,
        Duration::from_secs(u64::from(cfg.paper.intervalo_segundos)),
    );
    Ok(())
}

/// Banco padrão do modo `real`: demo e produção nunca dividem banco.
pub fn banco_real_padrao(ambiente: Ambiente) -> PathBuf {
    match ambiente {
        Ambiente::Demo => PathBuf::from("estado/binance-demo.db"),
        Ambiente::Producao => PathBuf::from("estado/binance-producao.db"),
    }
}

pub fn real(cfg: &Config, confirmo_dinheiro_real: bool, o: &OpcoesVivo) -> Result<()> {
    let ambiente = trava_real(cfg.testnet, confirmo_dinheiro_real, perguntar_no_terminal)?;
    // O binário lê o `.env` da pasta atual; o conteúdo nunca é mostrado.
    let dotenv = fs::read_to_string(".env").ok();
    let cred = credenciais(dotenv.as_deref())?;
    // Mercado e caminho são conferidos antes da rede.
    config_robo(
        cfg,
        autotrade_binance::VENUE,
        ambiente,
        &o.conta,
        Vec::new(),
    )?;
    let caminho = o
        .banco
        .clone()
        .unwrap_or_else(|| banco_real_padrao(ambiente));
    let mut b = abrir_travado(&caminho)?;
    let destino = DestinoImportacao {
        venue: autotrade_binance::VENUE.to_owned(),
        ambiente,
        conta: o.conta.clone(),
        moeda_cotacao: cfg.moeda_cotacao.clone(),
        capital_inicial_paper: None,
    };
    let modo = match ambiente {
        Ambiente::Demo => "demo",
        Ambiente::Producao => "real",
    };
    for l in importar_python(&mut b.banco, &o.estado_python, modo, &destino)? {
        eprintln!("{l}");
    }
    let cliente = cliente_real(cfg, ambiente, cred, &o.conta)?;
    let pares = cliente.selecionar_pares(
        &cfg.pares,
        &cfg.moeda_cotacao,
        usize::try_from(cfg.auto_top_n)?,
    )?;
    let config = config_robo(cfg, autotrade_binance::VENUE, ambiente, &o.conta, pares)?;
    if let Some(a) = aviso_orcamento(cfg) {
        eprintln!("{a}");
    }
    eprintln!(
        "Modo {} ativo | {} pares | banco {}",
        match ambiente {
            Ambiente::Demo => "DEMO (dinheiro fictício)",
            Ambiente::Producao => "REAL",
        },
        config.pares.len(),
        caminho.display()
    );
    let mut robo = Robo::novo(config, &mut b.banco, &cliente)?;
    rodar(
        &mut robo,
        o.ciclos,
        Duration::from_secs(u64::from(cfg.paper.intervalo_segundos)),
    );
    Ok(())
}

/// Intenções em `EM_CONCILIACAO`, uma por linha.
pub fn pendentes(banco: &Banco) -> Result<Vec<String>> {
    Ok(banco
        .intencoes_nos_estados(&[EstadoOrdem::EmConciliacao])?
        .iter()
        .map(|g| {
            let i = &g.intencao;
            format!(
                "{} | {} | {} | {} | {} | {} {:?} {} | desde {}",
                i.decision_id().como_str(),
                g.venue,
                i.ambiente(),
                i.conta(),
                i.mercado(),
                i.simbolo(),
                i.lado(),
                i.qtd(),
                g.atualizada_em.to_rfc3339()
            )
        })
        .collect())
}

/// `EM_CONCILIACAO → REJEITADA` com autor e motivo gravados (SPEC-003 R13). Não trava o banco:
/// o robô pode estar rodando; a transação do banco confere o estado.
pub fn rejeitar(banco: &mut Banco, decision_id: &str, autor: &str, motivo: &str) -> Result<()> {
    let d = DecisionId::novo(decision_id)?;
    banco.rejeitar_por_operador(
        &d,
        &ComandoOperador {
            autor: autor.to_owned(),
            motivo: motivo.to_owned(),
        },
        Utc::now(),
    )?;
    Ok(())
}

/// Vendas manuais ainda não liberadas nas posições do robô de todas as contas do banco
/// (R7b.D2), uma linha por símbolo.
pub fn vendas_manuais(banco: &Banco) -> Result<Vec<String>> {
    let mut linhas = Vec::new();
    for (venue, ambiente, conta, mercado) in banco.contas_com_intencoes()? {
        if mercado != Mercado::Spot {
            continue;
        }
        for p in banco.posicoes_abertas(&venue, ambiente, &conta, mercado)? {
            let livres: Vec<_> = banco
                .vendas_manuais_livres(&venue, ambiente, &conta, mercado, &p.simbolo)?
                .into_iter()
                .filter(|v| v.livre > Decimal::ZERO)
                .collect();
            if livres.is_empty() {
                continue;
            }
            let total: Decimal = livres.iter().map(|v| v.livre).sum();
            let provas: Vec<String> = livres
                .iter()
                .map(|v| format!("{} ({})", v.id_negocio, v.livre))
                .collect();
            linhas.push(format!(
                "{venue} | {ambiente} | {conta} | {} | posição do robô {} | vendido à mão e não \
                 liberado {total} | negócios {}",
                p.simbolo,
                p.qtd,
                provas.join(", ")
            ));
        }
    }
    Ok(linhas)
}

/// Conta escolhida para a liberação: a única com intenção no spot que bate com os filtros.
fn conta_para_liberar(
    banco: &Banco,
    venue: Option<&str>,
    ambiente: Option<Ambiente>,
    conta: Option<&str>,
) -> Result<(String, Ambiente, String)> {
    let contas: Vec<_> = banco
        .contas_com_intencoes()?
        .into_iter()
        .filter(|(v, a, c, m)| {
            *m == Mercado::Spot
                && venue.is_none_or(|x| x == v)
                && ambiente.is_none_or(|x| x == *a)
                && conta.is_none_or(|x| x == c)
        })
        .collect();
    match contas.as_slice() {
        [(v, a, c, _)] => Ok((v.clone(), *a, c.clone())),
        [] => bail!("nenhuma conta do robô no banco bate com --venue, --ambiente e --conta"),
        varias => bail!(
            "o banco tem {} contas do robô; escolha com --venue, --ambiente e --conta: {}",
            varias.len(),
            varias
                .iter()
                .map(|(v, a, c, _)| format!("{v}/{a}/{c}"))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// O que o operador pede em `autotrade operador liberar`.
pub struct OpcoesLiberar<'a> {
    pub simbolo: &'a str,
    pub qtd: &'a str,
    pub autor: &'a str,
    pub motivo: &'a str,
    pub venue: Option<&'a str>,
    pub ambiente: Option<Ambiente>,
    pub conta: Option<&'a str>,
}

/// Libera parte de uma posição do robô vendida fora dele (R7b.D2). Como `rejeitar`, não trava
/// o banco: a transação confere posição, vendas manuais e ordens sem desfecho.
pub fn liberar(banco: &mut Banco, o: &OpcoesLiberar<'_>) -> Result<String> {
    let simbolo: Simbolo = o
        .simbolo
        .parse()
        .map_err(|_| anyhow::anyhow!("símbolo inválido: {:?} (use BASE/COTACAO)", o.simbolo))?;
    let qtd: Decimal = o
        .qtd
        .parse()
        .map_err(|_| anyhow::anyhow!("quantidade inválida: {:?}", o.qtd))?;
    let (venue, ambiente, conta) = conta_para_liberar(banco, o.venue, o.ambiente, o.conta)?;
    let l = banco.liberar_venda_manual(
        &autotrade_armazenamento::PedidoLiberacao {
            venue: venue.clone(),
            ambiente,
            conta: conta.clone(),
            mercado: Mercado::Spot,
            simbolo,
            qtd,
            autor: o.autor.to_owned(),
            motivo: o.motivo.to_owned(),
        },
        Utc::now(),
    )?;
    let provas: Vec<String> = l.provas.iter().map(|(n, q)| format!("{n} ({q})")).collect();
    Ok(format!(
        "{venue}/{ambiente}/{conta} {}: {} liberado da posição do robô; orçamento devolvido {}; \
         provas {}; autor {}.",
        l.simbolo,
        l.qtd,
        l.orcamento_devolvido,
        provas.join(", "),
        l.autor
    ))
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::cell::Cell;
    use std::str::FromStr;

    use autotrade_dominio::Decimal;
    use autotrade_exchange::ExchangeFalsa;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    #[test]
    fn demo_nao_pergunta_nada() {
        let perguntou = Cell::new(false);
        for flag in [false, true] {
            let a = trava_real(true, flag, |_| {
                perguntou.set(true);
                Ok("OPERAR".into())
            })
            .unwrap();
            assert_eq!(a, Ambiente::Demo);
        }
        assert!(!perguntou.get());
    }

    #[test]
    fn dinheiro_real_sem_flag_bloqueia_sem_perguntar() {
        let perguntou = Cell::new(false);
        let e = trava_real(false, false, |_| {
            perguntou.set(true);
            Ok("OPERAR".into())
        })
        .unwrap_err();
        assert_eq!(e.to_string(), MSG_BLOQUEADO);
        assert!(!perguntou.get());
    }

    #[test]
    fn dinheiro_real_exige_digitar_operar() {
        let pergunta = std::cell::RefCell::new(String::new());
        let a = trava_real(false, true, |p| {
            *pergunta.borrow_mut() = p.to_owned();
            Ok("  OPERAR\r\n".into())
        })
        .unwrap();
        assert_eq!(a, Ambiente::Producao);
        assert_eq!(*pergunta.borrow(), PERGUNTA_OPERAR);
        for r in ["", "operar", "OPERAR AGORA", "sim", "\n"] {
            let e = trava_real(false, true, |_| Ok(r.to_owned())).unwrap_err();
            assert_eq!(e.to_string(), MSG_CANCELADO, "{r:?}");
        }
        let e = trava_real(false, true, |_| {
            Err(std::io::Error::other("entrada fechada"))
        })
        .unwrap_err();
        assert_eq!(e.to_string(), MSG_CANCELADO);
    }

    #[test]
    fn caminho_de_rede_e_recusado() {
        for c in [
            r"\\servidor\pasta\b.db",
            "//servidor/pasta/b.db",
            r"\\?\UNC\srv\p\b.db",
        ] {
            let e = conferir_caminho_local(Path::new(c)).unwrap_err();
            assert!(e.to_string().contains("pasta de rede"), "{c}: {e}");
        }
        for c in ["estado/b.db", r"D:\x\b.db", r"\\?\D:\x\b.db", "b.db"] {
            conferir_caminho_local(Path::new(c)).unwrap();
        }
    }

    struct Pasta(PathBuf);
    impl Drop for Pasta {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn pasta(nome: &str) -> Pasta {
        let p = std::env::temp_dir().join(format!("autotrade-cli-{}-{nome}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        Pasta(p)
    }

    #[test]
    fn um_processo_por_banco() {
        let p = pasta("trava");
        let caminho = p.0.join("sub").join("conta.db");
        let primeiro = abrir_travado(&caminho).unwrap();
        let e = abrir_travado(&caminho).err().unwrap();
        assert!(e.to_string().contains("só um processo por banco"), "{e}");
        // Outro banco na mesma pasta não é afetado.
        let outro = abrir_travado(&p.0.join("sub").join("outra.db")).unwrap();
        drop(primeiro);
        let de_novo = abrir_travado(&caminho).unwrap();
        drop((outro, de_novo));
    }

    fn cfg(texto: &str) -> Config {
        let c = Config::de_toml(texto).unwrap();
        c.validar().unwrap();
        c
    }

    fn btc() -> Simbolo {
        Simbolo::novo("BTC", "USDT").unwrap()
    }

    #[test]
    fn config_do_robo_vem_do_arquivo() {
        let c = cfg("timeframe = \"15m\"\n[orcamento]\nUSDT = 200\n\
                     [reconciliacao]\nconsultas_inconclusivas = 4\nintervalo_entre_consultas_s = 7\n\
                     espera_em_envio_s = 2");
        let r = config_robo(&c, "binance", Ambiente::Demo, "principal", vec![btc()]).unwrap();
        assert_eq!(r.venue, "binance");
        assert_eq!(r.conta, "principal");
        assert_eq!(r.pares, vec![btc()]);
        assert_eq!(r.moeda_cotacao, "USDT");
        assert_eq!(r.prazo_preparada, chrono::Duration::minutes(15), "1 candle");
        assert_eq!(r.reconciliacao.consultas_inconclusivas, 4);
        assert_eq!(
            r.reconciliacao.intervalo_entre_consultas,
            Duration::from_secs(7)
        );
        assert_eq!(r.reconciliacao.espera_em_envio, Duration::from_secs(2));
        let l = r.politica.limites("binance").unwrap();
        assert_eq!(l.orcamento("USDT"), Some(d("200")));
        assert_eq!(l.max_posicoes_abertas(), c.risco.max_posicoes_abertas);
        assert_eq!(l.perda_diaria_max_pct(), c.risco.perda_diaria_max_pct);
        assert!(r.politica.limites("paper").is_none());
        assert_eq!(r.politica.versao(), vp(&c));
        assert_eq!(r.risco, c.risco);

        let c2 = cfg("[reconciliacao]\nprazo_preparada_s = 90");
        let r2 = config_robo(&c2, "x", Ambiente::Demo, "c", vec![]).unwrap();
        assert_eq!(r2.prazo_preparada, chrono::Duration::seconds(90));
        assert!(
            r2.politica
                .limites("x")
                .unwrap()
                .orcamento("USDT")
                .is_none()
        );
    }

    fn vp(c: &Config) -> u32 {
        versao_politica(&c.perfil_ao_vivo().unwrap())
    }

    const RISCO_F: &str = "[futuros.risco]\nrisco_por_operacao_pct = 0.5\nstop_loss_pct = 1.5\n\
        max_alocacao_por_posicao_pct = 10\nmax_posicoes_abertas = 2\nperda_diaria_max_pct = 3\n";

    /// Futuros com perfil: `antes` entra entre `mercado` e o perfil, `depois` no fim.
    fn fut(antes: &str, depois: &str) -> Config {
        cfg(&format!("mercado = \"futuros\"\n{antes}{RISCO_F}{depois}"))
    }

    #[test]
    fn futuros_ao_vivo_e_recusado() {
        // sem perfil próprio: recusado pelo perfil (não usa o [risco] do spot)
        let c = cfg("mercado = \"futuros\"");
        let e = config_robo(&c, "binance", Ambiente::Demo, "c", vec![]).unwrap_err();
        assert!(e.to_string().contains("[futuros.risco]"), "{e}");
        // com perfil: o motor de futuros ainda não existe
        let c = fut("", "");
        let e = config_robo(&c, "binance", Ambiente::Demo, "c", vec![]).unwrap_err();
        assert!(e.to_string().contains("R8"), "{e}");
    }

    #[test]
    fn versao_muda_com_risco_e_orcamento() {
        let base = vp(&cfg(""));
        assert_eq!(base, vp(&cfg("")));
        assert_ne!(base, vp(&cfg("[orcamento]\nUSDT = 200")));
        assert_ne!(
            vp(&cfg("[orcamento]\nUSDT = 200")),
            vp(&cfg("[orcamento]\nUSDT = 201"))
        );
        assert_ne!(base, vp(&cfg("[risco]\nmax_posicoes_abertas = 4")));
        assert_eq!(
            base,
            vp(&cfg("[reconciliacao]\nespera_em_envio_s = 1")),
            "só risco e orçamento"
        );
        // no spot, o perfil de futuros não entra; em futuros, só ele (e a alavancagem)
        let so_spot = cfg("[orcamento]\nUSDT = 200");
        assert_eq!(
            vp(&so_spot),
            vp(&cfg(&format!("[orcamento]\nUSDT = 200\n{RISCO_F}")))
        );
        let f = vp(&fut("", ""));
        assert_ne!(f, base);
        assert_eq!(
            f,
            vp(&fut(
                "[risco]\nstop_loss_pct = 9\n[orcamento]\nUSDT = 7\n",
                ""
            ))
        );
        assert_ne!(f, vp(&fut("", "[futuros.orcamento]\nUSDT = 5\n")));
        assert_ne!(
            f,
            vp(&cfg(&format!(
                "mercado = \"futuros\"\n{}",
                RISCO_F.replace("stop_loss_pct = 1.5", "stop_loss_pct = 2")
            )))
        );
        assert_ne!(f, vp(&fut("[futuros]\nalavancagem = 3\n", "")));
    }

    #[test]
    fn aviso_sem_orcamento_da_moeda() {
        assert!(aviso_orcamento(&cfg("")).unwrap().contains("USDT"));
        assert!(aviso_orcamento(&cfg("[orcamento]\nBTC = 1")).is_some());
        assert!(aviso_orcamento(&cfg("[orcamento]\nUSDT = 0")).is_none());
        // futuros: o orçamento do spot não vale
        let a = aviso_orcamento(&fut("[orcamento]\nUSDT = 100\n", "")).unwrap();
        assert!(a.contains("[futuros.orcamento]"), "{a}");
        assert!(aviso_orcamento(&fut("", "[futuros.orcamento]\nUSDT = 50\n")).is_none());
    }

    #[test]
    fn paper_comeca_com_o_capital_da_config() {
        let p = pasta("paper");
        let b = abrir_travado(&p.0.join("paper.db")).unwrap();
        let c = cfg("[paper]\ncapital_inicial = 750\n[custos]\ntaxa_spot_pct = 0.2");
        let corretora = corretora_paper(&c, &b.banco, ExchangeFalsa::nova(), "paper").unwrap();
        let saldos = corretora.saldos().unwrap();
        let usdt: Vec<_> = saldos.iter().filter(|s| s.ativo == "USDT").collect();
        assert_eq!(usdt.len(), 1);
        assert_eq!(usdt[0].livre, d("750"));
    }

    fn cfg_enderecos() -> Config {
        cfg("[binance]\nrest_producao = \"https://prod.exemplo\"\n\
             rest_demo = \"https://demo.exemplo\"")
    }

    fn chaves_falsas() -> Credenciais {
        Credenciais::de_variaveis(|_| Some("chave-falsa-de-teste".into())).unwrap()
    }

    #[test]
    fn real_fala_so_com_o_endereco_do_ambiente_das_travas() {
        let c = cfg_enderecos();
        let demo = cliente_real(&c, Ambiente::Demo, chaves_falsas(), "principal").unwrap();
        assert_eq!(demo.base(), "https://demo.exemplo");
        assert_eq!(demo.ambiente(), Ambiente::Demo);
        assert!(demo.tem_credenciais());
        assert_eq!(demo.conta(), "principal");
        let prod = cliente_real(&c, Ambiente::Producao, chaves_falsas(), "principal").unwrap();
        assert_eq!(prod.base(), "https://prod.exemplo");
        assert_eq!(prod.ambiente(), Ambiente::Producao);
    }

    #[test]
    fn paper_le_dados_publicos_da_producao_sem_chaves() {
        let dados = cliente_dados_paper(&cfg_enderecos()).unwrap();
        assert_eq!(dados.base(), "https://prod.exemplo");
        assert!(!dados.tem_credenciais());
    }

    #[test]
    fn banco_padrao_separa_demo_e_producao() {
        assert_ne!(
            banco_real_padrao(Ambiente::Demo),
            banco_real_padrao(Ambiente::Producao)
        );
        assert_ne!(
            banco_real_padrao(Ambiente::Demo),
            PathBuf::from("estado/paper.db")
        );
    }

    #[test]
    fn resumo_mostra_a_leitura_e_alerta_a_divergencia() {
        use autotrade_armazenamento::{DivergenciaFill, ValoresFill};
        use autotrade_dominio::LadoOrdem;
        use autotrade_motor::RelatorioLeitura;

        let btc = Simbolo::novo("BTC", "USDT").unwrap();
        let valores = |qtd: &str| ValoresFill {
            client_order_id: "web_1".to_owned(),
            lado: LadoOrdem::Venda,
            qtd: d(qtd),
            preco: d("100"),
            comissao: d("0"),
            ativo_comissao: "USDT".to_owned(),
            pnl_realizado: d("0"),
        };
        let rel = RelatorioCiclo {
            negocios: RelatorioLeitura {
                fills_novos: 2,
                falhas: vec![(btc.clone(), "limite".to_owned())],
                interrompido: true,
                ordens_manuais: vec![
                    autotrade_exchange::OrdemAbertaConta {
                        client_order_id: "web_9".to_owned(),
                        id_externo: "9".to_owned(),
                        simbolo: btc.clone(),
                        lado: LadoOrdem::Venda,
                        tipo: "LIMIT".to_owned(),
                        qtd: d("0.5"),
                        qtd_executada: d("0.1"),
                        preco: Some(d("120")),
                    },
                    autotrade_exchange::OrdemAbertaConta {
                        client_order_id: "web_10".to_owned(),
                        id_externo: "10".to_owned(),
                        simbolo: btc.clone(),
                        lado: LadoOrdem::Venda,
                        tipo: "MARKET".to_owned(),
                        qtd: d("1"),
                        qtd_executada: d("0"),
                        preco: None,
                    },
                ],
            },
            vendas_manuais: vec![(btc.clone(), d("0.25"))],
            divergencias: vec![DivergenciaFill {
                venue: "binance".to_owned(),
                ambiente: Ambiente::Demo,
                conta: "principal".to_owned(),
                mercado: Mercado::Spot,
                simbolo: btc.clone(),
                id_negocio: "77".to_owned(),
                gravado: valores("0.5"),
                recebido: valores("0.7"),
                registrada_em: chrono::DateTime::UNIX_EPOCH,
            }],
            ..RelatorioCiclo::default()
        };
        let linhas = resumo_ciclo(&rel);
        assert!(
            linhas.contains(&"negócios: 2 fills novos, interrompida por limite de taxa".to_owned()),
            "{linhas:?}"
        );
        assert!(
            linhas
                .iter()
                .any(|l| l.starts_with("BTC/USDT: leitura falhou") && l.ends_with("limite")),
            "{linhas:?}"
        );
        let alerta = linhas
            .iter()
            .find(|l| l.starts_with("ALERTA: negócio 77 de BTC/USDT"))
            .unwrap();
        assert!(alerta.contains("gravado Venda 0.5 a 100"), "{alerta}");
        assert!(alerta.contains("recebido Venda 0.7 a 100"), "{alerta}");
        assert!(alerta.ends_with("vale o gravado"), "{alerta}");
        assert!(!alerta.contains("PnL"), "spot não mostra PnL: {alerta}");
        let mut futuros = valores("1");
        futuros.pnl_realizado = d("-2.5");
        assert_eq!(
            valores_fill(&futuros),
            "Venda 1 a 100, comissão 0 USDT, PnL realizado -2.5, ordem web_1"
        );
        let abertas: Vec<&String> = linhas
            .iter()
            .filter(|l| l.starts_with("ALERTA: ordem aberta fora do robô em BTC/USDT: Venda"))
            .collect();
        assert_eq!(abertas.len(), 2, "{linhas:?}");
        assert!(
            abertas[0].contains("LIMIT 0.4 a 120 (ordem web_9)"),
            "{}",
            abertas[0]
        );
        assert!(
            abertas[1].contains("MARKET 1 a mercado (ordem web_10)"),
            "{}",
            abertas[1]
        );
        assert!(
            linhas.iter().any(|l| l
                .starts_with("AVISO: BTC/USDT tem 0.25 vendido fora do robô e não liberado")
                && l.ends_with("`autotrade operador liberar`")),
            "{linhas:?}"
        );
        assert!(resumo_ciclo(&RelatorioCiclo::default()).is_empty());
    }

    #[test]
    fn resumo_mostra_os_alertas_de_futuros_e_o_funding_divergente() {
        use autotrade_dominio::{EstadoOrdem, Funding};
        use autotrade_motor::{ResultadoCancelamento, ResultadoEmissao};

        let btc = Simbolo::novo("BTC", "USDT").unwrap();
        let pago = |valor: &str| Funding {
            venue: "binance-futuros".to_owned(),
            ambiente: Ambiente::Demo,
            conta: "principal".to_owned(),
            simbolo: btc.clone(),
            id_externo: "f-1".to_owned(),
            valor: d(valor),
            ativo: "USDT".to_owned(),
            em: chrono::DateTime::UNIX_EPOCH,
        };
        let did = DecisionId::novo("x").unwrap();
        let rel = RelatorioCiclo {
            alertas: vec![(btc.clone(), "posição sem stop aceito".to_owned())],
            fundings_novos: 3,
            fundings_divergentes: vec![(pago("-0.5"), pago("-0.4"))],
            eventos: vec![
                Evento::StopCorretora {
                    simbolo: btc.clone(),
                    qtd: d("2"),
                    disparo: d("97"),
                    resultado: ResultadoEmissao::Bloqueada { decision_id: did },
                },
                Evento::CancelamentoStop {
                    simbolo: btc.clone(),
                    resultado: ResultadoCancelamento::Cancelada {
                        estado: EstadoOrdem::Cancelada,
                    },
                },
            ],
            ..RelatorioCiclo::default()
        };
        let linhas = resumo_ciclo(&rel);
        assert!(
            linhas.contains(&"ALERTA: BTC/USDT: posição sem stop aceito".to_owned()),
            "{linhas:?}"
        );
        assert!(
            linhas.contains(&"funding: 3 pagamentos novos".to_owned()),
            "{linhas:?}"
        );
        let f = linhas
            .iter()
            .find(|l| l.starts_with("ALERTA: funding f-1 de BTC/USDT"))
            .unwrap();
        assert!(f.contains("gravado -0.4 USDT"), "{f}");
        assert!(f.contains("recebido -0.5 USDT"), "{f}");
        assert!(f.ends_with("vale o gravado"), "{f}");
        assert!(
            linhas
                .iter()
                .any(|l| l.starts_with("BTC/USDT: stop na corretora 2 a 97: Bloqueada")),
            "{linhas:?}"
        );
        assert!(
            linhas
                .iter()
                .any(|l| l.starts_with("BTC/USDT: cancelamento do stop na corretora: Cancelada")),
            "{linhas:?}"
        );
    }
}
