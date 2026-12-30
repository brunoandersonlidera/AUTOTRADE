//! Negócio executado (contrato `Fill` da SPEC-004).

use crate::{Ambiente, ClientOrderId, DateTime, Decimal, LadoOrdem, Mercado, Simbolo, Utc};

/// Negócio executado numa corretora ou rede. Chave de deduplicação: venue, ambiente, conta,
/// mercado, símbolo e `id_negocio` (ids de corretora não são globais). As validações de valores
/// ficam com quem grava (armazenamento).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// Corretora ou rede.
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    /// Id da ordem na corretora.
    pub id_ordem: String,
    pub client_order_id: ClientOrderId,
    /// Id do negócio na corretora.
    pub id_negocio: String,
    pub lado: LadoOrdem,
    pub qtd: Decimal,
    pub preco: Decimal,
    pub comissao: Decimal,
    pub ativo_comissao: String,
    pub em: DateTime<Utc>,
}
