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
    /// PnL realizado que a corretora informa no negócio, na moeda de margem (futuros USDⓈ-M,
    /// `realizedPnl`; R8.D2). Zero no spot, onde o resultado sai dos lançamentos de base e
    /// cotação.
    pub pnl_realizado: Decimal,
    pub em: DateTime<Utc>,
}

/// Pagamento de funding de futuros (R8.D2): positivo = recebido, negativo = pago, na moeda de
/// margem. Chave: venue, ambiente, conta, símbolo e instante (a Binance cobra no máximo um
/// funding por símbolo e instante de liquidação).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Funding {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub simbolo: Simbolo,
    /// Id do pagamento na corretora (`tranId` na Binance).
    pub id_externo: String,
    pub valor: Decimal,
    pub ativo: String,
    pub em: DateTime<Utc>,
}
