//! Futuros USDⓈ-M (R8.D4): [`ClienteFuturos`], com a interface `Exchange` sobre a API
//! `/fapi`.
//!
//! **Fonte.** O dev não abre a documentação da Binance (revisão do R7b.D2). Os caminhos,
//! campos, pesos e códigos abaixo foram escritos do que já se sabia da API de futuros e estão
//! **a conferir pelo dono ou pelo revisor**, na documentação oficial (developers.binance.com,
//! "Derivatives Trading → USDⓈ-M Futures"). A lista do que conferir está na entrega R8.D4.
//!
//! O que este cliente usa:
//! - `POST /fapi/v1/order`: `MARKET` ou `STOP_MARKET`, `newClientOrderId` da intenção,
//!   `newOrderRespType=RESULT`, `reduceOnly=true` quando o pedido só reduz; no stop,
//!   `stopPrice` e `workingType=MARK_PRICE` (dispara pela marcação). Nunca `positionSide`
//!   (modo de posição única) nem `closePosition`;
//! - `GET /fapi/v1/order` e `DELETE /fapi/v1/order` com `origClientOrderId` (-2013 = a ordem
//!   não existe); cancelamento **só por id**, nunca `allOpenOrders`;
//! - `GET /fapi/v1/openOrders`, `GET /fapi/v1/userTrades` (com `realizedPnl`);
//! - `GET /fapi/v2/balance`, `GET /fapi/v2/positionRisk`, `GET /fapi/v1/premiumIndex`
//!   (marcação), `GET /fapi/v1/ticker/price`, `GET /fapi/v1/income` (`FUNDING_FEE`);
//! - preparação: `GET /fapi/v1/positionSide/dual`, `POST /fapi/v1/marginType` (`ISOLATED`),
//!   `POST /fapi/v1/leverage`, conferidos depois no `positionRisk`;
//! - `GET /fapi/v1/exchangeInfo`, `GET /fapi/v1/klines` e `GET /fapi/v1/time`.
//!
//! A resposta `RESULT` não traz os negócios. Uma ordem aceita com execução tem os fills lidos
//! no `userTrades` da própria ordem (consulta, nunca reenvio); se a leitura falha ou não soma a
//! quantidade executada, a criação vira [`ErroEnvio::ResultadoDesconhecido`] e a reconciliação
//! completa.
//!
//! `criar_ordem` confere, **antes** de enviar, e recusa sem sair da máquina
//! ([`ErroEnvio::Rejeitada`] com código 0 e "não enviada"):
//! 1. pedido do spot, quantidade ≤ 0, stop sem disparo positivo, stop sem `reduceOnly` (um stop
//!    que não só reduz poderia abrir a posição contrária), cliente sem credenciais;
//! 2. contrato fora de `TRADING`, que não é perpétuo, com margem em outro ativo que não a
//!    cotação, sem `MARKET` ou `STOP_MARKET`, ou com filtro desconhecido;
//! 3. quantidade no passo e nos limites de `LOT_SIZE` ∩ `MARKET_LOT_SIZE`; o disparo do stop no
//!    passo e nos limites de `PRICE_FILTER`;
//! 4. ordem que não só reduz: `qtd × marcação` acima do `MIN_NOTIONAL`.

mod conta;
mod info;
mod ordens;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use autotrade_dominio::config::{ConfigBinance, Timeframe};
use autotrade_dominio::{
    Ambiente, Candle, ClientOrderId, Credenciais, DateTime, Decimal, Mercado, Simbolo, TipoOrdem,
    Utc,
};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, Exchange, Fill, Funding, OrdemAbertaConta, OrdemRemota,
    PedidoOrdem, PosicaoCorretora, PreparoFuturos, RegrasSimbolo, RespostaCancelamento,
    RespostaOrdem, Saldo,
};

pub use info::InfoFuturos;

use crate::adaptador::VALIDADE_INFO;
use crate::http::{ClienteBinance, ErroBinance};
use crate::nome_binance;
use crate::ordens::{erro_consulta, nao_enviada};

/// Nome da corretora de futuros nos fills, no funding e no armazenamento.
pub const VENUE_FUTUROS: &str = "binance-futuros";

/// Cliente da API de futuros USDⓈ-M. Clones dividem o relógio, a suspensão por 429/418 e os
/// caches.
#[derive(Clone)]
pub struct ClienteFuturos {
    cli: ClienteBinance,
    info: Arc<Mutex<CacheInfo>>,
}

/// `exchangeInfo` por nome do contrato, com o instante da leitura.
type CacheInfo = HashMap<String, (InfoFuturos, DateTime<Utc>)>;

impl std::fmt::Debug for ClienteFuturos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClienteFuturos")
            .field("cli", &self.cli)
            .finish_non_exhaustive()
    }
}

impl ClienteFuturos {
    fn sobre(cli: ClienteBinance) -> Self {
        ClienteFuturos {
            cli,
            info: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Cliente para a base dada (o `wiremock` nos testes): ambiente demo, sem credenciais.
    pub fn com_base(base: impl Into<String>) -> Result<Self, ErroBinance> {
        Ok(ClienteFuturos::sobre(ClienteBinance::de_futuros(base)?))
    }

    /// Cliente do ambiente: base `rest_futuros(ambiente)` e `recvWindow` da seção `[binance]`.
    /// É a trava de ambiente: a demo só conhece `rest_futuros_demo`.
    pub fn para_ambiente(cfg: &ConfigBinance, ambiente: Ambiente) -> Result<Self, ErroBinance> {
        Ok(ClienteFuturos::sobre(
            ClienteBinance::de_futuros_no_ambiente(cfg, ambiente)?,
        ))
    }

    /// Credenciais dos pedidos assinados e a conta que identifica fills e fundings.
    pub fn com_credenciais(self, credenciais: Credenciais, conta: impl Into<String>) -> Self {
        ClienteFuturos {
            cli: self.cli.com_credenciais(credenciais, conta),
            info: self.info,
        }
    }

    /// Troca o relógio (testes).
    pub fn com_relogio(self, relogio: impl Fn() -> DateTime<Utc> + Send + Sync + 'static) -> Self {
        ClienteFuturos {
            cli: self.cli.com_relogio(relogio),
            info: self.info,
        }
    }

    /// Troca o tempo máximo de cada pedido (padrão 10 s).
    pub fn com_tempo_limite(self, tempo_limite: Duration) -> Result<Self, ErroBinance> {
        Ok(ClienteFuturos {
            cli: self.cli.com_tempo_limite(tempo_limite)?,
            info: self.info,
        })
    }

    pub fn base(&self) -> &str {
        self.cli.base()
    }

    pub fn ambiente(&self) -> Ambiente {
        self.cli.ambiente()
    }

    pub fn conta(&self) -> &str {
        self.cli.conta()
    }

    pub fn tem_credenciais(&self) -> bool {
        self.cli.tem_credenciais()
    }

    pub fn recv_window_ms(&self) -> u32 {
        self.cli.recv_window_ms()
    }

    /// Fim da suspensão por 429/418, se ainda valer.
    pub fn suspenso_ate(&self) -> Option<DateTime<Utc>> {
        self.cli.suspenso_ate()
    }

    /// Mede o deslocamento do relógio pelo `GET /fapi/v1/time`.
    pub fn sincronizar_relogio(&self) -> Result<i64, ErroBinance> {
        self.cli.sincronizar_relogio()
    }

    /// `exchangeInfo` do contrato, do cache se lido há menos de [`VALIDADE_INFO`].
    pub fn info_vigente(&self, simbolo: &Simbolo) -> Result<InfoFuturos, ErroBinance> {
        let nome = nome_binance(simbolo);
        let agora = self.cli.agora();
        {
            let cache = self.info.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((i, lido)) = cache.get(&nome)
                && *lido <= agora
                && agora - *lido < VALIDADE_INFO
            {
                return Ok(i.clone());
            }
        }
        let i = self.info_contrato(simbolo)?;
        self.info
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(nome, (i.clone(), agora));
        Ok(i)
    }

    /// Passos 2 a 4 do topo do módulo.
    fn conferir_filtros(&self, p: &PedidoOrdem) -> Result<(), ErroEnvio> {
        let falha_leitura = |o: &str, e: ErroBinance| match e {
            ErroBinance::LimiteTaxa { tentar_apos, .. } => ErroEnvio::LimiteTaxa { tentar_apos },
            outro => nao_enviada(format!("{o}: {outro}")),
        };
        let info = self
            .info_vigente(&p.simbolo)
            .map_err(|e| falha_leitura("exchangeInfo", e))?;
        if let Some(m) = info.bloqueio() {
            return Err(nao_enviada(m));
        }
        let regras = info
            .regras()
            .map_err(|e| falha_leitura("exchangeInfo", e))?;
        regras
            .conferir_qtd(p.qtd)
            .map_err(|e| nao_enviada(format!("{}: {e}", info.nome)))?;
        if let TipoOrdem::StopMercado { disparo } = p.tipo
            && let Some(m) = info.preco_fora(disparo)
        {
            return Err(nao_enviada(format!("{}: disparo {m}", info.nome)));
        }
        if !p.reduzir_apenas && !regras.nocional_minimo.is_zero() {
            let marcacao = self
                .marcacao(&p.simbolo)
                .map_err(|e| falha_leitura("premiumIndex", e))?;
            regras
                .conferir_nocional(p.qtd, marcacao)
                .map_err(|e| nao_enviada(format!("{}: {e}", info.nome)))?;
        }
        Ok(())
    }
}

/// Motivo de um pedido não poder ir a futuros, sem consultar nada.
fn recusa_local(p: &PedidoOrdem) -> Option<&'static str> {
    if p.mercado != Mercado::Futuros {
        Some("pedido do spot no cliente de futuros")
    } else if p.qtd <= Decimal::ZERO {
        Some("quantidade deve ser maior que zero")
    } else {
        match p.tipo {
            TipoOrdem::Mercado => None,
            TipoOrdem::StopMercado { disparo } if disparo <= Decimal::ZERO => {
                Some("disparo do stop deve ser maior que zero")
            }
            TipoOrdem::StopMercado { .. } if !p.reduzir_apenas => {
                Some("stop só com reduceOnly: sem ele, poderia abrir a posição contrária")
            }
            TipoOrdem::StopMercado { .. } => None,
        }
    }
}

impl Exchange for ClienteFuturos {
    fn criar_ordem(&self, pedido: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        if let Some(m) = recusa_local(pedido) {
            return Err(nao_enviada(m));
        }
        if !self.tem_credenciais() {
            return Err(nao_enviada("sem credenciais"));
        }
        self.conferir_filtros(pedido)?;
        self.enviar_ordem(pedido)
    }

    fn consultar_ordem_por_client_id(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        self.consultar_ordem(simbolo, client_order_id)
    }

    fn ordens_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        self.ordens_abertas_do(simbolo)
    }

    fn ordens_abertas_da_conta(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemAbertaConta>, ErroConsulta> {
        self.ordens_abertas_da_conta_do(simbolo)
    }

    fn negocios(&self, simbolo: &Simbolo, desde: &Cursor) -> Result<Vec<Fill>, ErroConsulta> {
        self.negocios_do(simbolo, desde)
    }

    fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta> {
        self.saldos_da_carteira()
    }

    fn cancelar_ordem(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio> {
        self.cancelar(simbolo, client_order_id)
    }

    fn candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        limite: usize,
    ) -> Result<Vec<Candle>, ErroConsulta> {
        self.cli
            .candles(simbolo, timeframe, limite)
            .map_err(|e| erro_consulta(e, simbolo))
    }

    fn regras_simbolo(&self, simbolo: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta> {
        self.info_vigente(simbolo)
            .and_then(|i| i.regras())
            .map_err(|e| erro_consulta(e, simbolo))
    }

    fn preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        self.ultimo_preco(simbolo)
            .map_err(|e| erro_consulta(e, simbolo))
    }

    fn preco_marcacao(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        self.marcacao(simbolo)
            .map_err(|e| erro_consulta(e, simbolo))
    }

    fn posicao_futuros(&self, simbolo: &Simbolo) -> Result<PosicaoCorretora, ErroConsulta> {
        self.posicao(simbolo).map(|p| p.posicao)
    }

    fn preparar_futuros(
        &self,
        simbolo: &Simbolo,
        alavancagem: u32,
    ) -> Result<PreparoFuturos, ErroConsulta> {
        self.preparar(simbolo, alavancagem)
    }

    fn fundings(
        &self,
        simbolo: &Simbolo,
        desde: DateTime<Utc>,
    ) -> Result<Vec<Funding>, ErroConsulta> {
        self.fundings_do(simbolo, desde)
    }
}
