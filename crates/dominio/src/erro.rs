use crate::ordem::EstadoOrdem;

/// Erros de validação do domínio. Nenhum deles carrega segredo.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroDominio {
    #[error("símbolo inválido: {0:?} (formato BASE/COTACAO, letras maiúsculas e dígitos)")]
    SimboloInvalido(String),
    #[error("valor inválido: {0:?}")]
    ValorInvalido(String),
    #[error("candle inválido: {0}")]
    CandleInvalido(&'static str),
    #[error("posição inválida: {0}")]
    PosicaoInvalida(&'static str),
    #[error("intenção inválida: {0}")]
    IntencaoInvalida(&'static str),
    #[error("configuração inválida: {0}")]
    ConfigInvalida(String),
    #[error("transição de ordem inválida: {de} -> {para}")]
    TransicaoInvalida { de: EstadoOrdem, para: EstadoOrdem },
}
