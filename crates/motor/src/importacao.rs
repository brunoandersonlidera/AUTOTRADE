//! Importação das posições do robô Python (`estado/<modo>_spot.json`, R7.D4).
//!
//! O Python grava, por arquivo, `posicoes` (símbolo → `simbolo`, `lado`, `qtd`, `entrada`,
//! `stop`, `alvo`, `aberta_em`), `dia`, `capital_inicio_dia`, `ultimo_candle` e, no paper,
//! `caixa` (`referencia/python/robo/corretoras.py`). Aqui:
//!
//! - cada posição vira uma posição do robô Rust, com stop e alvo, numa transação só (tudo ou
//!   nada, [`Banco::importar_posicoes`]);
//! - os números do JSON são floats do Python: viram `Decimal` pelo menor texto que volta ao
//!   mesmo float (o mesmo que o `repr` do Python escreveu), sem arredondar;
//! - no paper, o `caixa` vira saldo do razão: cotação livre = `caixa` − Σ `qtd × entrada`, que
//!   dá o mesmo capital que o Python calculava;
//! - a base da perda diária do Python vale se for de hoje;
//! - `ultimo_candle` não é importado: com a posição importada, o mesmo cruzamento não abre uma
//!   segunda entrada, e um cruzamento de baixa no candle já tratado vende o que o Python
//!   venderia.
//!
//! O arquivo nunca é alterado nem apagado. Um arquivo que mudou depois de importado para o robô
//! (o Python rodou de novo?) é erro: o operador confere antes de continuar.

use std::collections::BTreeMap;
use std::path::Path;
use std::str::FromStr;

use autotrade_armazenamento::{
    Banco, CaixaImportado, Importacao, PosicaoImportada, Protecao, ResultadoImportacao,
};
use autotrade_dominio::{Ambiente, DateTime, Decimal, Simbolo, Utc};
use chrono::NaiveDate;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::ErroMotor;

#[derive(Deserialize)]
struct EstadoPython {
    posicoes: BTreeMap<String, PosicaoPython>,
    #[serde(default)]
    dia: Option<String>,
    #[serde(default)]
    capital_inicio_dia: Option<f64>,
    #[serde(default)]
    caixa: Option<f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PosicaoPython {
    simbolo: String,
    lado: i64,
    qtd: f64,
    entrada: f64,
    stop: f64,
    alvo: Option<f64>,
    aberta_em: String,
}

/// Para onde as posições do arquivo vão.
#[derive(Debug, Clone)]
pub struct DestinoImportacao {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub moeda_cotacao: String,
    /// `Some(capital_inicial)` no paper: o `caixa` do arquivo vira saldo do razão.
    pub capital_inicial_paper: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelatorioImportacao {
    SemArquivo,
    Importada { posicoes: Vec<Simbolo> },
    JaImportada { em: DateTime<Utc> },
}

fn erro(arquivo: &str, m: impl std::fmt::Display) -> ErroMotor {
    ErroMotor::Importacao(format!("{arquivo}: {m}"))
}

/// Float do JSON → `Decimal` exato do texto que o Python escreveu.
fn decimal(arquivo: &str, campo: &str, v: f64) -> Result<Decimal, ErroMotor> {
    if !v.is_finite() {
        return Err(erro(arquivo, format!("{campo} não é um número finito")));
    }
    Decimal::from_str(&v.to_string())
        .map_err(|_| erro(arquivo, format!("{campo} fora do alcance: {v}")))
}

/// `"BTC/USDT"` (ccxt) → símbolo. Futuros (`"BTC/USDT:USDT"`) não entram aqui.
fn simbolo(arquivo: &str, s: &str) -> Result<Simbolo, ErroMotor> {
    s.parse::<Simbolo>()
        .map_err(|_| erro(arquivo, format!("símbolo {s:?} não é BASE/COTAÇÃO")))
}

/// Lê, confere e monta a importação, sem gravar.
pub fn ler_estado_python(
    nome: &str,
    bytes: &[u8],
    destino: &DestinoImportacao,
    agora: DateTime<Utc>,
) -> Result<Importacao, ErroMotor> {
    let estado: EstadoPython =
        serde_json::from_slice(bytes).map_err(|e| erro(nome, format!("JSON inválido: {e}")))?;
    let mut posicoes = Vec::with_capacity(estado.posicoes.len());
    for (chave, p) in &estado.posicoes {
        if *chave != p.simbolo {
            return Err(erro(
                nome,
                format!("chave {chave:?} ≠ simbolo {:?}", p.simbolo),
            ));
        }
        if p.lado != 1 {
            return Err(erro(
                nome,
                format!(
                    "{chave}: lado {} (no spot só há posição comprada, lado 1)",
                    p.lado
                ),
            ));
        }
        let s = simbolo(nome, &p.simbolo)?;
        if s.cotacao() != destino.moeda_cotacao {
            return Err(erro(
                nome,
                format!("{chave} fora da moeda de cotação {}", destino.moeda_cotacao),
            ));
        }
        let aberta_em = DateTime::parse_from_rfc3339(&p.aberta_em)
            .map_err(|_| {
                erro(
                    nome,
                    format!("{chave}: aberta_em {:?} inválido", p.aberta_em),
                )
            })?
            .with_timezone(&Utc);
        posicoes.push(PosicaoImportada {
            simbolo: s,
            qtd: decimal(nome, "qtd", p.qtd)?,
            entrada: decimal(nome, "entrada", p.entrada)?,
            protecao: Protecao {
                stop: decimal(nome, "stop", p.stop)?,
                alvo: p.alvo.map(|a| decimal(nome, "alvo", a)).transpose()?,
            },
            aberta_em,
        });
    }
    let caixa = match destino.capital_inicial_paper {
        None => None,
        Some(capital) => {
            let caixa = estado
                .caixa
                .ok_or_else(|| erro(nome, "arquivo do paper sem caixa"))?;
            let caixa = decimal(nome, "caixa", caixa)?;
            let comprometido: Decimal = posicoes.iter().map(|p| p.qtd * p.entrada).sum();
            if caixa < comprometido {
                return Err(erro(
                    nome,
                    format!(
                        "o caixa ({caixa}) não cobre as posições a preço de entrada \
                         ({comprometido}); a corretora paper do Rust não tem saldo negativo"
                    ),
                ));
            }
            Some(CaixaImportado {
                ativo: destino.moeda_cotacao.clone(),
                ajuste: caixa - capital,
            })
        }
    };
    let hoje = agora.date_naive();
    let base_do_dia = match (&estado.dia, estado.capital_inicio_dia) {
        (Some(dia), Some(cap)) if NaiveDate::parse_from_str(dia, "%Y-%m-%d") == Ok(hoje) => {
            Some((hoje, decimal(nome, "capital_inicio_dia", cap)?))
        }
        _ => None,
    };
    let hash = Sha256::digest(bytes);
    let sha256 = hash.iter().map(|b| format!("{b:02x}")).collect();
    Ok(Importacao {
        venue: destino.venue.clone(),
        ambiente: destino.ambiente,
        conta: destino.conta.clone(),
        arquivo: nome.to_owned(),
        sha256,
        posicoes,
        caixa,
        base_do_dia,
        em: agora,
    })
}

/// Importa o arquivo, se existir. Chamar com o banco travado, antes do laço.
pub fn importar_estado_python(
    banco: &mut Banco,
    caminho: &Path,
    destino: &DestinoImportacao,
    agora: DateTime<Utc>,
) -> Result<RelatorioImportacao, ErroMotor> {
    let nome = caminho
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| caminho.display().to_string());
    let bytes = match std::fs::read(caminho) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(RelatorioImportacao::SemArquivo);
        }
        Err(e) => return Err(erro(&nome, format!("não foi possível ler: {e}"))),
    };
    let imp = ler_estado_python(&nome, &bytes, destino, agora)?;
    match banco.importar_posicoes(&imp)? {
        ResultadoImportacao::Importada { .. } => Ok(RelatorioImportacao::Importada {
            posicoes: imp.posicoes.into_iter().map(|p| p.simbolo).collect(),
        }),
        ResultadoImportacao::JaImportada { em } => Ok(RelatorioImportacao::JaImportada { em }),
        ResultadoImportacao::ArquivoMudou { em } => Err(erro(
            &nome,
            format!(
                "mudou depois da importação de {} (o robô Python rodou de novo?). Confira as \
                 posições na corretora e tire o arquivo de {} antes de continuar; nada foi \
                 alterado",
                em.to_rfc3339(),
                caminho
                    .parent()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default()
            ),
        )),
    }
}
