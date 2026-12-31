//! Cliente HTTP, assinatura dos pedidos e tradução de erros.
//!
//! Regras da documentação oficial (general-api-information e errors, conferidas em 30/12/2026,
//! páginas modificadas em 28/12/2026):
//! - 429 (limite de taxa) e 418 (IP bloqueado por insistir depois do 429) trazem `Retry-After`
//!   em segundos. O cliente **suspende** todo pedido (público ou assinado, em todos os clones)
//!   até o fim da espera, sem ir à rede; quem decide tentar de novo é o ciclo.
//! - 5xx: "the execution status is UNKNOWN and could have been a success".
//! - -1007: "Timeout waiting for response from backend server. Send status unknown; execution
//!   status unknown."
//! - -1021: `timestamp` fora do `recvWindow`; o deslocamento do relógio é descartado e medido de
//!   novo no próximo pedido assinado (o pedido recusado **não** é repetido).
//!
//! Consultas ([`ClienteBinance::get`]) devolvem [`ErroBinance`]. Envios de ordem e
//! cancelamento ([`ler_envio`]) devolvem [`ErroEnvio`]:
//!
//! | Situação | `ErroEnvio` |
//! |---|---|
//! | suspenso, 429, 418 | `LimiteTaxa` |
//! | não saiu da máquina (sem credenciais, relógio do servidor indisponível) | `Rejeitada { codigo: 0 }` |
//! | falha de rede ou timeout depois de começar o envio | `ResultadoDesconhecido` |
//! | 3xx (redirecionamento não é seguido), 5xx, -1007, 409, 4xx sem código da Binance, corpo perdido ou ilegível depois de 200 | `ResultadoDesconhecido` |
//! | 4xx com código da Binance | `Rejeitada { codigo, motivo }` |
//!
//! Nenhuma camada repete um envio (CLAUDE.md, regra 5). Mensagens de erro nunca trazem a URL
//! (`without_url`), a query assinada, a assinatura ou a chave.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use autotrade_dominio::config::ConfigBinance;
use autotrade_dominio::{Ambiente, ClientOrderId, Credenciais, DateTime, Utc};
use autotrade_exchange::{ErroConsulta, ErroEnvio};
use reqwest::blocking::Client;
use reqwest::header::{HeaderValue, RETRY_AFTER};
use reqwest::{Method, StatusCode};
use serde::Deserialize;

use crate::assinatura::{assinar, query};
use crate::info::InfoSimbolo;

/// Espera usada quando um 429/418 vem sem `Retry-After` legível.
const ESPERA_PADRAO: Duration = Duration::from_secs(60);

/// Tempo máximo de um pedido (a Binance desiste do seu lado em 10 s, -1007).
const TEMPO_LIMITE_PADRAO: Duration = Duration::from_secs(10);

/// `recvWindow` padrão da Binance (ms).
const RECV_WINDOW_PADRAO: u32 = 5000;

/// Códigos da Binance usados aqui (página "Error codes", 30/12/2026).
pub(crate) const COD_TIMEOUT: i64 = -1007;
pub(crate) const COD_TIMESTAMP: i64 = -1021;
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

/// Qual API o cliente fala: muda só os caminhos públicos comuns (relógio e candles). O cliente
/// de futuros ([`crate::ClienteFuturos`]) é o único que monta um com `Futuros`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Produto {
    Spot,
    Futuros,
}

impl Produto {
    pub(crate) fn caminho_tempo(self) -> &'static str {
        match self {
            Produto::Spot => "/api/v3/time",
            Produto::Futuros => "/fapi/v1/time",
        }
    }

    pub(crate) fn caminho_klines(self) -> &'static str {
        match self {
            Produto::Spot => "/api/v3/klines",
            Produto::Futuros => "/fapi/v1/klines",
        }
    }
}

/// Estado compartilhado entre os clones do cliente.
#[derive(Debug, Default)]
struct Estado {
    /// Relógio do servidor menos o local, em ms. `None` = medir antes do próximo assinado.
    deslocamento_ms: Option<i64>,
    /// Suspensão por 429/418: status e fim da espera.
    suspenso: Option<(u16, DateTime<Utc>)>,
    /// `exchangeInfo` por nome do par, com o instante da leitura.
    info: HashMap<String, (InfoSimbolo, DateTime<Utc>)>,
    /// `clientOrderId` por (par, `orderId`): o `myTrades` não traz o `clientOrderId`.
    ids: HashMap<(String, i64), ClientOrderId>,
}

/// Cliente da API Spot.
#[derive(Clone)]
pub struct ClienteBinance {
    base: String,
    http: Client,
    relogio: Relogio,
    estado: Arc<Mutex<Estado>>,
    credenciais: Option<Credenciais>,
    ambiente: Ambiente,
    conta: String,
    recv_window_ms: u32,
    produto: Produto,
}

impl std::fmt::Debug for ClienteBinance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClienteBinance")
            .field("base", &self.base)
            .field("produto", &self.produto)
            .field("ambiente", &self.ambiente)
            .field("conta", &self.conta)
            .field("com_credenciais", &self.credenciais.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct CorpoErro {
    code: i64,
    #[serde(default)]
    msg: String,
}

fn codigo_do_corpo(corpo: &str) -> Option<CorpoErro> {
    serde_json::from_str::<CorpoErro>(corpo).ok()
}

/// Resposta crua de um pedido que chegou à Binance.
pub(crate) struct Resposta {
    status: StatusCode,
    tentar_apos: Duration,
    corpo: Result<String, String>,
}

/// Pedido que não teve resposta HTTP.
pub(crate) enum Falha {
    /// Suspenso por 429/418 anterior: nada foi enviado.
    Suspenso { status: u16, tentar_apos: Duration },
    /// Não saiu da máquina.
    NaoEnviado(String),
    /// Falha de rede ou timeout: pode ter chegado.
    Rede(String),
}

/// Sem seguir redirecionamento: um pedido assinado nunca é reenviado a outro endereço. Um 3xx
/// volta como resposta (consulta: `Recusada`; envio: `ResultadoDesconhecido`).
fn cliente_http(tempo_limite: Duration) -> Result<Client, ErroBinance> {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(tempo_limite)
        .user_agent("autotrade")
        .build()
        .map_err(|e| ErroBinance::Indisponivel(format!("cliente http: {}", e.without_url())))
}

impl ClienteBinance {
    /// Cliente para a base REST dada (o endereço do `wiremock` nos testes). Ambiente demo, sem
    /// credenciais, `recvWindow` 5000 ms. Para o robô, use [`ClienteBinance::para_ambiente`].
    pub fn com_base(base: impl Into<String>) -> Result<Self, ErroBinance> {
        Ok(ClienteBinance {
            base: base.into().trim_end_matches('/').to_owned(),
            http: cliente_http(TEMPO_LIMITE_PADRAO)?,
            relogio: Arc::new(Utc::now),
            estado: Arc::new(Mutex::new(Estado::default())),
            credenciais: None,
            ambiente: Ambiente::Demo,
            conta: String::new(),
            recv_window_ms: RECV_WINDOW_PADRAO,
            produto: Produto::Spot,
        })
    }

    /// Cliente de futuros sobre a base dada (só o [`crate::ClienteFuturos`] usa).
    pub(crate) fn de_futuros(base: impl Into<String>) -> Result<Self, ErroBinance> {
        let mut c = ClienteBinance::com_base(base)?;
        c.produto = Produto::Futuros;
        Ok(c)
    }

    /// Cliente de futuros do ambiente: `rest_futuros(ambiente)` e o `recvWindow` da config.
    pub(crate) fn de_futuros_no_ambiente(
        cfg: &ConfigBinance,
        ambiente: Ambiente,
    ) -> Result<Self, ErroBinance> {
        let mut c = ClienteBinance::de_futuros(cfg.rest_futuros(ambiente))?;
        c.ambiente = ambiente;
        c.recv_window_ms = cfg.recv_window_ms;
        Ok(c)
    }

    pub(crate) fn produto(&self) -> Produto {
        self.produto
    }

    /// Cliente do ambiente, com a base e o `recvWindow` da configuração (`[binance]`). O
    /// ambiente sai de `Config::ambiente()`: demo, salvo `testnet = false`.
    pub fn para_ambiente(cfg: &ConfigBinance, ambiente: Ambiente) -> Result<Self, ErroBinance> {
        let mut c = ClienteBinance::com_base(cfg.rest(ambiente))?;
        c.ambiente = ambiente;
        c.recv_window_ms = cfg.recv_window_ms;
        Ok(c)
    }

    /// Credenciais para os pedidos assinados e a conta que identifica os fills.
    pub fn com_credenciais(mut self, credenciais: Credenciais, conta: impl Into<String>) -> Self {
        self.credenciais = Some(credenciais);
        self.conta = conta.into();
        self
    }

    /// Troca o relógio (testes): decide quais candles já fecharam e o `timestamp` assinado.
    pub fn com_relogio(
        mut self,
        relogio: impl Fn() -> DateTime<Utc> + Send + Sync + 'static,
    ) -> Self {
        self.relogio = Arc::new(relogio);
        self
    }

    /// Troca o tempo máximo de cada pedido (padrão 10 s).
    pub fn com_tempo_limite(mut self, tempo_limite: Duration) -> Result<Self, ErroBinance> {
        self.http = cliente_http(tempo_limite)?;
        Ok(self)
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn ambiente(&self) -> Ambiente {
        self.ambiente
    }

    pub fn conta(&self) -> &str {
        &self.conta
    }

    pub fn tem_credenciais(&self) -> bool {
        self.credenciais.is_some()
    }

    pub fn recv_window_ms(&self) -> u32 {
        self.recv_window_ms
    }

    pub(crate) fn agora(&self) -> DateTime<Utc> {
        (self.relogio)()
    }

    fn estado(&self) -> MutexGuard<'_, Estado> {
        self.estado.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Deslocamento medido (servidor − local, ms), se houver.
    pub fn deslocamento_relogio_ms(&self) -> Option<i64> {
        self.estado().deslocamento_ms
    }

    pub(crate) fn guardar_deslocamento(&self, ms: i64) {
        self.estado().deslocamento_ms = Some(ms);
    }

    /// `exchangeInfo` do par lido há menos de `validade`.
    pub(crate) fn info_em_cache(
        &self,
        nome: &str,
        validade: chrono::Duration,
    ) -> Option<InfoSimbolo> {
        let agora = self.agora();
        self.estado()
            .info
            .get(nome)
            .filter(|(_, lido)| agora - *lido < validade && *lido <= agora)
            .map(|(i, _)| i.clone())
    }

    pub(crate) fn guardar_info(&self, info: &InfoSimbolo) {
        let agora = self.agora();
        self.estado()
            .info
            .insert(info.nome.clone(), (info.clone(), agora));
    }

    pub(crate) fn id_em_cache(&self, nome: &str, order_id: i64) -> Option<ClientOrderId> {
        self.estado().ids.get(&(nome.to_owned(), order_id)).cloned()
    }

    pub(crate) fn guardar_id(&self, nome: &str, order_id: i64, cid: &ClientOrderId) {
        self.estado()
            .ids
            .insert((nome.to_owned(), order_id), cid.clone());
    }

    /// Fim da suspensão por 429/418, se ainda valer.
    pub fn suspenso_ate(&self) -> Option<DateTime<Utc>> {
        let agora = self.agora();
        self.estado()
            .suspenso
            .and_then(|(_, ate)| (ate > agora).then_some(ate))
    }

    /// Envia um pedido e devolve a resposta crua. Respeita e registra a suspensão por 429/418;
    /// um -1021 descarta o deslocamento do relógio.
    fn transportar(
        &self,
        metodo: Method,
        caminho: &str,
        consulta: &str,
        chave: Option<HeaderValue>,
    ) -> Result<Resposta, Falha> {
        let agora = self.agora();
        if let Some((status, ate)) = self.estado().suspenso
            && agora < ate
        {
            return Err(Falha::Suspenso {
                status,
                tentar_apos: (ate - agora).to_std().unwrap_or_default(),
            });
        }
        let url = if consulta.is_empty() {
            format!("{}{caminho}", self.base)
        } else {
            format!("{}{caminho}?{consulta}", self.base)
        };
        let mut pedido = self.http.request(metodo, &url);
        if let Some(v) = chave {
            pedido = pedido.header("X-MBX-APIKEY", v);
        }
        let r = pedido
            .send()
            .map_err(|e| Falha::Rede(format!("{caminho}: {}", e.without_url())))?;
        let status = r.status();
        let mut tentar_apos = Duration::ZERO;
        if status == StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 418 {
            tentar_apos = r
                .headers()
                .get(RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map_or(ESPERA_PADRAO, Duration::from_secs);
            let ate = agora + chrono::Duration::from_std(tentar_apos).unwrap_or_default();
            let mut e = self.estado();
            if e.suspenso.is_none_or(|(_, antes)| antes < ate) {
                e.suspenso = Some((status.as_u16(), ate));
            }
        }
        let corpo = r
            .text()
            .map_err(|e| format!("{caminho}: {}", e.without_url()));
        if !status.is_success()
            && let Ok(texto) = &corpo
            && codigo_do_corpo(texto).is_some_and(|c| c.code == COD_TIMESTAMP)
        {
            self.estado().deslocamento_ms = None;
        }
        Ok(Resposta {
            status,
            tentar_apos,
            corpo,
        })
    }

    /// `GET` público e leitura do JSON.
    pub(crate) fn get<T: for<'de> Deserialize<'de>>(
        &self,
        caminho: &str,
        consulta: &[(&str, String)],
    ) -> Result<T, ErroBinance> {
        ler_consulta(
            caminho,
            self.transportar(Method::GET, caminho, &query(consulta), None),
        )
    }

    /// Pedido assinado (`SIGNED`): parâmetros + `recvWindow` + `timestamp` (relógio local +
    /// deslocamento do servidor, medido antes do primeiro), `signature` por último e a chave no
    /// cabeçalho `X-MBX-APIKEY`.
    pub(crate) fn assinado(
        &self,
        metodo: Method,
        caminho: &str,
        parametros: &[(&str, String)],
    ) -> Result<Resposta, Falha> {
        let cred = self
            .credenciais
            .as_ref()
            .ok_or_else(|| Falha::NaoEnviado("sem credenciais".to_owned()))?;
        let mut chave = HeaderValue::from_str(cred.api_key().expor())
            .map_err(|_| Falha::NaoEnviado("chave da API com caractere inválido".to_owned()))?;
        chave.set_sensitive(true);
        let deslocamento = match self.deslocamento_relogio_ms() {
            Some(d) => d,
            None => self.sincronizar_relogio().map_err(|e| match e {
                ErroBinance::LimiteTaxa {
                    status,
                    tentar_apos,
                } => Falha::Suspenso {
                    status,
                    tentar_apos,
                },
                outro => Falha::NaoEnviado(format!("relógio do servidor: {outro}")),
            })?,
        };
        let timestamp = self.agora().timestamp_millis() + deslocamento;
        let mut texto = query(parametros);
        if !texto.is_empty() {
            texto.push('&');
        }
        texto.push_str(&format!(
            "recvWindow={}&timestamp={timestamp}",
            self.recv_window_ms
        ));
        let assinatura = assinar(cred.api_secret(), &texto)
            .ok_or_else(|| Falha::NaoEnviado("assinatura".to_owned()))?;
        texto.push_str("&signature=");
        texto.push_str(&assinatura);
        self.transportar(metodo, caminho, &texto, Some(chave))
    }
}

/// Leitura de uma consulta.
pub(crate) fn ler_consulta<T: for<'de> Deserialize<'de>>(
    caminho: &str,
    r: Result<Resposta, Falha>,
) -> Result<T, ErroBinance> {
    let r = match r {
        Ok(r) => r,
        Err(Falha::Suspenso {
            status,
            tentar_apos,
        }) => {
            return Err(ErroBinance::LimiteTaxa {
                status,
                tentar_apos,
            });
        }
        Err(Falha::NaoEnviado(m) | Falha::Rede(m)) => return Err(ErroBinance::Indisponivel(m)),
    };
    let status = r.status;
    if status == StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 418 {
        return Err(ErroBinance::LimiteTaxa {
            status: status.as_u16(),
            tentar_apos: r.tentar_apos,
        });
    }
    if status.is_server_error() {
        return Err(ErroBinance::Indisponivel(format!(
            "{caminho}: HTTP {}",
            status.as_u16()
        )));
    }
    let corpo = r.corpo.map_err(ErroBinance::Indisponivel)?;
    if !status.is_success() {
        return Err(match codigo_do_corpo(&corpo) {
            Some(e) if e.code == COD_SIMBOLO_INVALIDO => ErroBinance::SimboloDesconhecido(e.msg),
            Some(e) => ErroBinance::Recusada {
                status: status.as_u16(),
                codigo: e.code,
                mensagem: e.msg,
            },
            None => ErroBinance::Recusada {
                status: status.as_u16(),
                codigo: 0,
                mensagem: format!("corpo sem código ({} bytes)", corpo.len()),
            },
        });
    }
    serde_json::from_str(&corpo)
        .map_err(|e| ErroBinance::RespostaInvalida(format!("{caminho}: {e}")))
}

/// Leitura do envio de uma ordem ou de um cancelamento (tabela no topo do módulo).
pub(crate) fn ler_envio<T: for<'de> Deserialize<'de>>(
    caminho: &str,
    r: Result<Resposta, Falha>,
) -> Result<T, ErroEnvio> {
    ler_envio_com(caminho, r, &[COD_TIMEOUT])
}

/// [`ler_envio`] com a lista de códigos da Binance que deixam o resultado desconhecido (no spot,
/// só o -1007; futuros acrescenta outros).
pub(crate) fn ler_envio_com<T: for<'de> Deserialize<'de>>(
    caminho: &str,
    r: Result<Resposta, Falha>,
    codigos_desconhecidos: &[i64],
) -> Result<T, ErroEnvio> {
    let desconhecido = |m: String| ErroEnvio::ResultadoDesconhecido(format!("{caminho}: {m}"));
    let r = match r {
        Ok(r) => r,
        Err(Falha::Suspenso { tentar_apos, .. }) => {
            return Err(ErroEnvio::LimiteTaxa { tentar_apos });
        }
        Err(Falha::NaoEnviado(m)) => {
            return Err(ErroEnvio::Rejeitada {
                codigo: 0,
                motivo: format!("não enviada: {m}"),
            });
        }
        Err(Falha::Rede(m)) => return Err(ErroEnvio::ResultadoDesconhecido(m)),
    };
    let status = r.status;
    if status == StatusCode::TOO_MANY_REQUESTS || status.as_u16() == 418 {
        return Err(ErroEnvio::LimiteTaxa {
            tentar_apos: r.tentar_apos,
        });
    }
    if status.is_server_error() {
        return Err(desconhecido(format!("HTTP {}", status.as_u16())));
    }
    let corpo = r.corpo.map_err(ErroEnvio::ResultadoDesconhecido)?;
    if !status.is_success() {
        return Err(match codigo_do_corpo(&corpo) {
            Some(e) if codigos_desconhecidos.contains(&e.code) => {
                desconhecido(format!("código {}", e.code))
            }
            _ if status == StatusCode::CONFLICT => desconhecido("HTTP 409".to_owned()),
            Some(e) => ErroEnvio::Rejeitada {
                codigo: e.code,
                motivo: e.msg,
            },
            None => desconhecido(format!("HTTP {} sem código da binance", status.as_u16())),
        });
    }
    serde_json::from_str(&corpo).map_err(|e| desconhecido(format!("aceita, corpo ilegível: {e}")))
}
