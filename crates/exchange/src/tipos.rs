//! Tipos trocados com a corretora. Dinheiro, preço e quantidade em `Decimal`.

use std::time::Duration;

use autotrade_dominio::{
    ClientOrderId, DateTime, Decimal, EstadoOrdem, Intencao, LadoOrdem, Mercado, Simbolo,
    TipoOrdem, Utc,
};

/// O que vai para a corretora ao criar uma ordem. Sai de uma [`Intencao`] já persistida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoOrdem {
    pub client_order_id: ClientOrderId,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub reduzir_apenas: bool,
}

impl PedidoOrdem {
    pub fn da_intencao(i: &Intencao) -> Self {
        PedidoOrdem {
            client_order_id: i.client_order_id().clone(),
            mercado: i.mercado(),
            simbolo: i.simbolo().clone(),
            lado: i.lado(),
            tipo: i.tipo(),
            qtd: i.qtd(),
            reduzir_apenas: i.reduzir_apenas(),
        }
    }
}

/// Estado de uma ordem segundo a corretora.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EstadoRemoto {
    Aberta,
    Parcial,
    Preenchida,
    Cancelada,
    Expirada,
    Rejeitada,
}

impl EstadoRemoto {
    /// Estado local correspondente (SPEC-003).
    pub fn estado_local(self) -> EstadoOrdem {
        match self {
            EstadoRemoto::Aberta => EstadoOrdem::Aberta,
            EstadoRemoto::Parcial => EstadoOrdem::Parcial,
            EstadoRemoto::Preenchida => EstadoOrdem::Preenchida,
            EstadoRemoto::Cancelada => EstadoOrdem::Cancelada,
            EstadoRemoto::Expirada => EstadoOrdem::Expirada,
            EstadoRemoto::Rejeitada => EstadoOrdem::Rejeitada,
        }
    }

    /// Ordem ainda viva na corretora.
    pub fn viva(self) -> bool {
        matches!(self, EstadoRemoto::Aberta | EstadoRemoto::Parcial)
    }
}

/// Ordem como a corretora a descreve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdemRemota {
    pub client_order_id: ClientOrderId,
    /// Id da ordem na corretora (texto; ids de corretora não são globais, SPEC-004).
    pub id_externo: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub qtd_executada: Decimal,
    pub estado: EstadoRemoto,
}

/// Resposta de uma criação aceita: a ordem e os fills que vieram junto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaOrdem {
    pub ordem: OrdemRemota,
    pub fills: Vec<Fill>,
}

/// Resposta de um cancelamento aceito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaCancelamento {
    pub ordem: OrdemRemota,
}

/// Negócio executado (contrato `Fill` da SPEC-004).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// Corretora ou rede.
    pub venue: String,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    /// Id da ordem na corretora.
    pub id_ordem: String,
    pub client_order_id: ClientOrderId,
    /// Id do negócio na corretora; com venue, conta e mercado forma a chave de deduplicação.
    pub id_negocio: String,
    pub lado: LadoOrdem,
    pub qtd: Decimal,
    pub preco: Decimal,
    pub comissao: Decimal,
    pub ativo_comissao: String,
    pub em: DateTime<Utc>,
}

/// Ponto de leitura dos negócios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cursor {
    /// Desde o primeiro negócio disponível.
    Inicio,
    /// Depois do negócio com este `id_negocio`.
    AposNegocio(String),
}

/// Saldo de um ativo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saldo {
    pub ativo: String,
    pub livre: Decimal,
    pub bloqueado: Decimal,
}

/// Filtros do símbolo (LOT_SIZE, PRICE_FILTER, NOTIONAL na Binance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegrasSimbolo {
    pub simbolo: Simbolo,
    pub qtd_minima: Decimal,
    pub qtd_maxima: Decimal,
    pub passo_qtd: Decimal,
    pub passo_preco: Decimal,
    pub nocional_minimo: Decimal,
}

/// Erro ao criar ou cancelar ordem. Nenhuma variante autoriza reenvio automático.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroEnvio {
    /// Recusa definitiva da corretora (filtro, saldo, ordem duplicada) → `REJEITADA`.
    #[error("rejeitada pela corretora (código {codigo}): {motivo}")]
    Rejeitada { codigo: i64, motivo: String },
    /// Timeout, -1007, 5xx: a ordem pode ou não existir → `INCERTA` e reconciliação.
    #[error("resultado desconhecido: {0}")]
    ResultadoDesconhecido(String),
    /// 429/418: nada foi enviado; quem decide se e quando tentar é o operador ou o próximo ciclo.
    #[error("limite de taxa; tentar após {tentar_apos:?}")]
    LimiteTaxa { tentar_apos: Duration },
}

/// Erro ao consultar. Consulta que falha é inconclusiva, nunca "não existe".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroConsulta {
    #[error("corretora indisponível: {0}")]
    Indisponivel(String),
    #[error("limite de taxa; tentar após {tentar_apos:?}")]
    LimiteTaxa { tentar_apos: Duration },
    #[error("cursor de negócios desconhecido: {0:?}")]
    CursorInvalido(String),
    #[error("símbolo sem dados: {0}")]
    SimboloDesconhecido(Simbolo),
}
