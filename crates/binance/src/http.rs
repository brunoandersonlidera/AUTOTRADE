//! Cliente HTTP e tradução de erros.
//!
//! Regras de erro dos endpoints públicos (general-api-information, 30/12/2026):
//! - 429 (limite de taxa) e 418 (IP bloqueado por insistir depois do 429) trazem `Retry-After`
//!   em segundos → [`ErroBinance::LimiteTaxa`]. Nada é repetido aqui: quem decide é o ciclo.
//! - 5xx e falha de rede → [`ErroBinance::Indisponivel`].
//! - 4xx com `{"code": -1121, ...}` (símbolo inválido) → [`ErroBinance::SimboloDesconhecido`].
//! - Outros 4xx → [`ErroBinance::Recusada`] com código e mensagem (dado da corretora, não
//!   instrução).
//! - Corpo que não é o esperado → [`ErroBinance::RespostaInvalida`].

use std::sync::Arc;
use std::time::Duration;

use autotrade_dominio::{DateTime, Utc};
use autotrade_exchange::ErroConsulta;
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use serde::Deserialize;

/// Espera usada quando um 429/418 vem sem `Retry-After` legível.
const ESPERA_PADRAO: Duration = Duration::from_secs(60);

/// Código da Binance para símbolo inválido.
pub(crate) const COD_SIMBOLO_INVALIDO: i64 = -1121;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroBinance {
    #[error("binance indisponível: {0}")]
    Indisponivel(String),
    #[error("limite de taxa (HTTP {status}); tentar após {tentar_apos:?}")]
    LimiteTaxa { status: u16, tentar_apos: Duration },
    #[error("símbolo desconhecido na binance: {0}")]
    SimboloDesconhecido(String),
    #[error("recusada pela binance (HTTP {status}, código {codigo}): {mensagem}")]
    Recusada {
        status: u16,
        codigo: i64,
        mensagem: String,
    },
    #[error("resposta inválida da binance: {0}")]
    RespostaInvalida(String),
}

impl From<ErroBinance> for ErroConsulta {
    fn from(e: ErroBinance) -> Self {
        match e {
            ErroBinance::LimiteTaxa { tentar_apos, .. } => ErroConsulta::LimiteTaxa { tentar_apos },
            outro => ErroConsulta::Indisponivel(outro.to_string()),
        }
    }
}

type Relogio = Arc<dyn Fn() -> DateTime<Utc> + Send + Sync>;

/// Cliente da API Spot. Sem credenciais na R6.D1 (só endpoints públicos).
#[derive(Clone)]
pub struct ClienteBinance {
    base: String,
    http: Client,
    relogio: Relogio,
}

impl std::fmt::Debug for ClienteBinance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClienteBinance")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct CorpoErro {
    code: i64,
    #[serde(default)]
    msg: String,
}

impl ClienteBinance {
    /// Cliente para a base REST dada (ex.: `https://demo-api.binance.com`, ou o endereço do
    /// `wiremock` nos testes). A escolha da base por ambiente, com demo como padrão, é da R6.D2.
    pub fn com_base(base: impl Into<String>) -> Result<Self, ErroBinance> {
        let http = Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("autotrade")
            .build()
            .map_err(|e| ErroBinance::Indisponivel(format!("cliente http: {e}")))?;
        Ok(ClienteBinance {
            base: base.into().trim_end_matches('/').to_owned(),
            http,
            relogio: Arc::new(Utc::now),
        })
    }

    /// Troca o relógio (testes): decide quais candles já fecharam.
    pub fn com_relogio(
        mut self,
        relogio: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Self {
        self.relogio = Arc::new(relogio);
        self
    }

    pub(crate) fn agora(&self) -> DateTime<Utc> {
        (self.relogio)()
    }

    /// `GET` público e leitura do JSON.
    pub(crate) fn get<T: for<'de> Deserialize<'de>>(
        &self,
        caminho: &str,
        consulta: &[(&str, String)],
    ) -> Result<T, ErroBinance> {
        let url = format!("{}{caminho}", self.base);
        let resposta = self
            .http
            .get(&url)
            .query(consulta)
            .send()
            .map_err(|e| ErroBinance::Indisponivel(format!("{caminho}: {e}")))?;
        ler(caminho, resposta)
    }
}

fn ler<T: for<'de> Deserialize<'de>>(caminho: &str, r: Response) -> Result<T, ErroBinance> {
    let status = r.status();
    if status == StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 418 {
        let tentar_apos = r
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map_or(ESPERA_PADRAO, Duration::from_secs);
        return Err(ErroBinance::LimiteTaxa {
            status: status.as_u16(),
            tentar_apos,
        });
    }
    if status.is_server_error() {
        return Err(ErroBinance::Indisponivel(format!(
            "{caminho}: HTTP {}",
            status.as_u16()
        )));
    }
    let corpo = r
        .text()
        .map_err(|e| ErroBinance::Indisponivel(format!("{caminho}: {e}")))?;
    if !status.is_success() {
        return Err(match serde_json::from_str::<CorpoErro>(&corpo) {
            Ok(e) if e.code == COD_SIMBOLO_INVALIDO => ErroBinance::SimboloDesconhecido(e.msg),
            Ok(e) => ErroBinance::Recusada {
                status: status.as_u16(),
                codigo: e.code,
                mensagem: e.msg,
            },
            Err(_) => ErroBinance::Recusada {
                status: status.as_u16(),
                codigo: 0,
                mensagem: format!("corpo sem código ({} bytes)", corpo.len()),
            },
        });
    }
    serde_json::from_str(&corpo)
        .map_err(|e| ErroBinance::RespostaInvalida(format!("{caminho}: {e}")))
}
