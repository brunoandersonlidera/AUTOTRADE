//! Laço ao vivo, emissor, reconciliador e paper.
//!
//! O laço do robô (R7.D1, [`Robo`]), a corretora paper ([`CorretoraPaper`]), o emissor de
//! ordens (R4.D3) e o reconciliador (R4.D4). Só o emissor chama [`Exchange::criar_ordem`], uma vez
//! por decisão, depois de gravar `EM_ENVIO`; nada aqui reenvia criação ou cancelamento.
//!
//! [`Exchange::criar_ordem`]: autotrade_exchange::Exchange::criar_ordem

pub mod emissor;
pub mod importacao;
pub mod paper;
pub mod reconciliador;
pub mod robo;

pub use emissor::{
    Decisao, Finalidade, PedidoEmissao, ResultadoCancelamento, ResultadoEmissao, cancelar,
    client_order_id, decisao_de, decisao_stop_corretora, decision_id, emitir, emitir_entrada,
    emitir_stop_corretora,
};
pub use importacao::{
    DestinoImportacao, RelatorioImportacao, importar_estado_python, ler_estado_python,
};
pub use paper::{CorretoraPaper, ParametrosPaper, VENUE_PAPER, saldos_do_razao};
pub use reconciliador::{
    ItemReconciliacao, ParametrosReconciliacao, RelatorioLeitura, RelatorioReconciliacao,
    acompanhar, ler_negocios, reconciliar,
};
pub use robo::{ConfigRobo, Evento, MotivoSaida, RelatorioCiclo, Robo};

use autotrade_armazenamento::ErroArmazenamento;
use autotrade_dominio::ErroDominio;

#[derive(Debug, thiserror::Error)]
pub enum ErroMotor {
    #[error(transparent)]
    Armazenamento(#[from] ErroArmazenamento),
    #[error(transparent)]
    Dominio(#[from] ErroDominio),
    #[error("decisão inválida: {0}")]
    DecisaoInvalida(String),
    /// A corretora respondeu sobre outra ordem ou conta: nada foi gravado da resposta.
    #[error("resposta inconsistente da corretora: {0}")]
    RespostaInconsistente(String),
    /// Importação do Python recusada (nada foi gravado).
    #[error("importação do Python: {0}")]
    Importacao(String),
}
