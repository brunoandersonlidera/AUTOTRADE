//! `Exchange` para a Binance Spot (R6.D3).
//!
//! `criar_ordem` confere tudo o que sabe **antes** de enviar, e um pedido que não passa é
//! recusado sem sair da máquina ([`ErroEnvio::Rejeitada`] com código 0 e "não enviada"):
//!
//! 1. recusa local do pedido (futuros, stop, `reduzir_apenas`, quantidade ≤ 0) e cliente sem
//!    credenciais;
//! 2. `exchangeInfo` do par, do cache se lido há menos de [`VALIDADE_INFO`];
//! 3. bloqueio: par fora de `TRADING`, sem spot, sem `MARKET`, ou com filtro desconhecido;
//! 4. quantidade no passo, no mínimo e no máximo de `LOT_SIZE` ∩ `MARKET_LOT_SIZE`
//!    ([`InfoSimbolo::regras`]). Não arredonda: a quantidade da intenção já gravada é a que
//!    vai, ou nada vai. Quem arredonda, antes de gravar, é o motor, com
//!    [`RegrasSimbolo::quantizar_qtd`](autotrade_exchange::RegrasSimbolo::quantizar_qtd), que
//!    só arredonda para baixo;
//! 5. se um mínimo ou máximo nocional vale para ordem a mercado, `qtd × avgPrice` dentro dele.
//!
//! `MAX_POSITION`, `MAX_NUM_ORDERS` e os filtros de preço percentual não são conferidos aqui:
//! a Binance recusa (4xx com código → `Rejeitada`), o que também é seguro.

use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{Candle, ClientOrderId, Decimal, Simbolo};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, Exchange, Fill, OrdemAbertaConta, OrdemRemota, PedidoOrdem,
    RegrasSimbolo, RespostaCancelamento, RespostaOrdem, Saldo,
};

use crate::http::{ClienteBinance, ErroBinance};
use crate::info::InfoSimbolo;
use crate::nome_binance;
use crate::ordens::{erro_consulta, nao_enviada, recusa_local};

/// Por quanto tempo o `exchangeInfo` de um par vale sem nova leitura.
pub const VALIDADE_INFO: chrono::Duration = chrono::Duration::minutes(15);

impl ClienteBinance {
    /// `exchangeInfo` do par, do cache se ainda vale ([`VALIDADE_INFO`]).
    pub fn info_vigente(&self, simbolo: &Simbolo) -> Result<InfoSimbolo, ErroBinance> {
        if let Some(i) = self.info_em_cache(&nome_binance(simbolo), VALIDADE_INFO) {
            return Ok(i);
        }
        let i = self.info_simbolo(simbolo)?;
        self.guardar_info(&i);
        Ok(i)
    }

    /// Passos 2 a 5 do topo do módulo.
    fn conferir_filtros(&self, p: &PedidoOrdem) -> Result<(), ErroEnvio> {
        let falha_leitura = |o: &str, e: ErroBinance| match e {
            ErroBinance::LimiteTaxa { tentar_apos, .. } => ErroEnvio::LimiteTaxa { tentar_apos },
            outro => nao_enviada(format!("{o}: {outro}")),
        };
        let info = self
            .info_vigente(&p.simbolo)
            .map_err(|e| falha_leitura("exchangeInfo", e))?;
        if let Some(m) = info.bloqueio_a_mercado() {
            return Err(nao_enviada(m));
        }
        let regras = info
            .regras()
            .map_err(|e| falha_leitura("exchangeInfo", e))?;
        regras
            .conferir_qtd(p.qtd)
            .map_err(|e| nao_enviada(format!("{}: {e}", info.nome)))?;
        let maximo = info.nocional_maximo_a_mercado();
        if !regras.nocional_minimo.is_zero() || maximo.is_some() {
            let preco = self
                .preco_medio(&p.simbolo)
                .map_err(|e| falha_leitura("avgPrice", e))?;
            regras
                .conferir_nocional(p.qtd, preco)
                .map_err(|e| nao_enviada(format!("{}: {e}", info.nome)))?;
            if let Some(m) = maximo
                && p.qtd * preco > m
            {
                return Err(nao_enviada(format!(
                    "{}: valor {} acima do máximo {m}",
                    info.nome,
                    p.qtd * preco
                )));
            }
        }
        Ok(())
    }
}

impl Exchange for ClienteBinance {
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
        self.saldos_da_conta()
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
        ClienteBinance::candles(self, simbolo, timeframe, limite)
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
}
