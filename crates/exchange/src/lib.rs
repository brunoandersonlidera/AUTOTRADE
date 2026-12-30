//! Interface com a corretora (SPEC-005) e uma corretora falsa programável para os testes.
//!
//! A interface é síncrona; o adaptador real (crate `autotrade-binance`) pode usar `tokio` por
//! dentro. Este crate não conhece HTTP nem abre conexão de rede. Só o emissor do `motor` chama
//! [`Exchange::criar_ordem`], e nenhuma camada reenvia sozinha uma criação ou um cancelamento
//! (CLAUDE.md, regra 5): um [`ErroEnvio::ResultadoDesconhecido`] vira `INCERTA` e vai para a
//! reconciliação.

mod falsa;
mod tipos;

pub use falsa::{Cancelamento, Comportamento, ExchangeFalsa, Metodo};
pub use tipos::{
    Cursor, ErroConsulta, ErroEnvio, ErroQuantizacao, EstadoRemoto, Fill, Funding,
    OrdemAbertaConta, OrdemRemota, PedidoOrdem, PosicaoCorretora, PreparoFuturos, RegrasSimbolo,
    RespostaCancelamento, RespostaOrdem, Saldo,
};

use autotrade_dominio::config::Timeframe;
use autotrade_dominio::{Candle, ClientOrderId, DateTime, Decimal, Simbolo, Utc};

/// Operações com a corretora. `&self` em tudo: implementações guardam estado com mutabilidade
/// interior (cliente HTTP, relógio, contadores).
pub trait Exchange {
    /// Envia uma ordem nova com o `client_order_id` do pedido. Chamada uma vez por intenção; um
    /// erro [`ErroEnvio::ResultadoDesconhecido`] não autoriza reenvio.
    fn criar_ordem(&self, pedido: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio>;

    /// Procura a ordem pelo `client_order_id`. `Ok(None)` = a corretora respondeu que não a
    /// conhece; erro = não foi possível saber.
    fn consultar_ordem_por_client_id(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta>;

    /// Ordens do símbolo ainda vivas na corretora (`ABERTA` ou `PARCIAL`).
    fn ordens_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta>;

    /// Todas as ordens vivas do símbolo na conta, de qualquer tipo, inclusive as abertas à mão
    /// (R7b.D2). Só para alertar: o robô não decide nada com elas. O padrão usa
    /// [`Exchange::ordens_abertas`], que só conhece as ordens do robô.
    fn ordens_abertas_da_conta(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemAbertaConta>, ErroConsulta> {
        Ok(self
            .ordens_abertas(simbolo)?
            .into_iter()
            .map(OrdemAbertaConta::from)
            .collect())
    }

    /// Negócios (fills) do símbolo depois do cursor, na ordem em que aconteceram.
    fn negocios(&self, simbolo: &Simbolo, desde: &Cursor) -> Result<Vec<Fill>, ErroConsulta>;

    /// Saldos da conta.
    fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta>;

    /// Cancela a ordem pelo `client_order_id`. Também não é reenviado sozinho.
    fn cancelar_ordem(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio>;

    /// Últimos `limite` candles do símbolo, só os fechados.
    fn candles(
        &self,
        simbolo: &Simbolo,
        timeframe: Timeframe,
        limite: usize,
    ) -> Result<Vec<Candle>, ErroConsulta>;

    /// Filtros de quantidade e preço do símbolo.
    fn regras_simbolo(&self, simbolo: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta>;

    /// Último preço negociado do símbolo (o laço confere stops e alvos com ele a cada ciclo).
    fn preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta>;

    // --- futuros (R8.D2). O padrão é "não suportada": o adaptador spot não tem nada disso, e
    // quem chama em futuros trata o erro como consulta que falhou (nunca como "sem posição").

    /// Preço de marcação do símbolo (futuros confere stops e alvos com ele).
    fn preco_marcacao(&self, simbolo: &Simbolo) -> Result<Decimal, ErroConsulta> {
        let _ = simbolo;
        Err(ErroConsulta::NaoSuportada("preço de marcação".to_owned()))
    }

    /// Posição de futuros da conta no símbolo.
    fn posicao_futuros(&self, simbolo: &Simbolo) -> Result<PosicaoCorretora, ErroConsulta> {
        let _ = simbolo;
        Err(ErroConsulta::NaoSuportada("posição de futuros".to_owned()))
    }

    /// Pede margem isolada e a `alavancagem` para o símbolo e devolve o que a corretora ficou
    /// usando (R8.D3). Não é ordem: repetir não abre nem fecha nada. Quem chama confere a
    /// resposta e não opera o símbolo se ela não bater.
    fn preparar_futuros(
        &self,
        simbolo: &Simbolo,
        alavancagem: u32,
    ) -> Result<PreparoFuturos, ErroConsulta> {
        let _ = (simbolo, alavancagem);
        Err(ErroConsulta::NaoSuportada(
            "preparação de futuros".to_owned(),
        ))
    }

    /// Pagamentos de funding do símbolo a partir de `desde` (inclusive), na ordem do instante.
    fn fundings(
        &self,
        simbolo: &Simbolo,
        desde: DateTime<Utc>,
    ) -> Result<Vec<Funding>, ErroConsulta> {
        let _ = (simbolo, desde);
        Err(ErroConsulta::NaoSuportada("funding".to_owned()))
    }
}
