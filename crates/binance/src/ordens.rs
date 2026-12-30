//! Ordens no spot (documentação conferida em 30/12/2026: trading-endpoints, account-endpoints,
//! enums e errors):
//!
//! - `POST /api/v3/order` (peso 1): `MARKET` com `quantity` (ativo base), `newClientOrderId` da
//!   intenção e `newOrderRespType=FULL`, que traz os `fills` (price, qty, commission,
//!   commissionAsset, tradeId);
//! - `GET /api/v3/order` (peso 4) com `origClientOrderId`; -2013 "Order does not exist." =
//!   a corretora não conhece a ordem;
//! - `DELETE /api/v3/order` (peso 1) com `origClientOrderId`.
//!
//! Estados da Binance → [`EstadoRemoto`]: `NEW` e `PENDING_NEW` → aberta; `PENDING_CANCEL`
//! ("currently unused") → aberta; `PARTIALLY_FILLED` → parcial; `FILLED` → preenchida;
//! `CANCELED` → cancelada; `REJECTED` → rejeitada; `EXPIRED` e `EXPIRED_IN_MATCH` → expirada.
//! Estado fora da lista é resposta inconsistente.
//!
//! Uma resposta 200 que não confere com o pedido (outro símbolo, outro `clientOrderId`,
//! quantidade executada maior que a pedida, fills que não somam a executada) não é tratada
//! como sucesso nem como recusa: na criação e no cancelamento vira
//! [`ErroEnvio::ResultadoDesconhecido`], que leva à reconciliação.
//!
//! A quantização pelos filtros é da R6.D3: aqui a quantidade vai como veio.

use autotrade_dominio::{
    ClientOrderId, DateTime, Decimal, Fill, LadoOrdem, Mercado, Simbolo, TipoOrdem,
};
use autotrade_exchange::{
    ErroConsulta, ErroEnvio, EstadoRemoto, OrdemRemota, PedidoOrdem, RespostaCancelamento,
    RespostaOrdem,
};
use reqwest::Method;
use serde::Deserialize;

use crate::http::{ClienteBinance, ErroBinance, ler_consulta, ler_envio};
use crate::nome_binance;

/// Nome da corretora nos fills e no armazenamento.
pub const VENUE: &str = "binance";

/// -2013: a ordem não existe.
const COD_ORDEM_INEXISTENTE: i64 = -2013;

const CAMINHO_ORDEM: &str = "/api/v3/order";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrdemBruta {
    symbol: String,
    order_id: i64,
    client_order_id: String,
    #[serde(default)]
    orig_client_order_id: Option<String>,
    orig_qty: String,
    executed_qty: String,
    status: String,
    #[serde(rename = "type")]
    tipo: String,
    side: String,
    #[serde(default)]
    transact_time: Option<i64>,
    #[serde(default)]
    fills: Vec<FillBruto>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FillBruto {
    price: String,
    qty: String,
    commission: String,
    commission_asset: String,
    trade_id: i64,
}

/// Qual campo traz o `clientOrderId` da ordem: no cancelamento, `clientOrderId` é o id do
/// próprio cancelamento e o da ordem vem em `origClientOrderId`.
#[derive(Clone, Copy)]
enum CampoId {
    Ordem,
    Original,
}

fn estado(s: &str) -> Option<EstadoRemoto> {
    Some(match s {
        "NEW" | "PENDING_NEW" | "PENDING_CANCEL" => EstadoRemoto::Aberta,
        "PARTIALLY_FILLED" => EstadoRemoto::Parcial,
        "FILLED" => EstadoRemoto::Preenchida,
        "CANCELED" => EstadoRemoto::Cancelada,
        "REJECTED" => EstadoRemoto::Rejeitada,
        "EXPIRED" | "EXPIRED_IN_MATCH" => EstadoRemoto::Expirada,
        _ => return None,
    })
}

fn lado(s: &str) -> Option<LadoOrdem> {
    match s {
        "BUY" => Some(LadoOrdem::Compra),
        "SELL" => Some(LadoOrdem::Venda),
        _ => None,
    }
}

fn lado_binance(l: LadoOrdem) -> &'static str {
    match l {
        LadoOrdem::Compra => "BUY",
        LadoOrdem::Venda => "SELL",
    }
}

fn decimal(s: &str, campo: &str) -> Result<Decimal, String> {
    s.parse::<Decimal>()
        .ok()
        .filter(|d| *d >= Decimal::ZERO)
        .ok_or_else(|| format!("{campo} não é decimal ≥ 0: {s:?}"))
}

/// Confere a resposta contra o pedido e monta a ordem.
fn conferir(
    b: &OrdemBruta,
    simbolo: &Simbolo,
    cid: &ClientOrderId,
    campo: CampoId,
) -> Result<OrdemRemota, String> {
    let nome = nome_binance(simbolo);
    if b.symbol != nome {
        return Err(format!("símbolo {} em vez de {nome}", b.symbol));
    }
    let id_resposta = match campo {
        CampoId::Ordem => Some(b.client_order_id.as_str()),
        CampoId::Original => b.orig_client_order_id.as_deref(),
    };
    if id_resposta != Some(cid.como_str()) {
        return Err(format!(
            "clientOrderId {id_resposta:?} em vez de {:?}",
            cid.como_str()
        ));
    }
    if b.tipo != "MARKET" {
        return Err(format!("tipo {} não suportado", b.tipo));
    }
    let lado = lado(&b.side).ok_or_else(|| format!("lado {:?}", b.side))?;
    let estado = estado(&b.status).ok_or_else(|| format!("estado {:?}", b.status))?;
    let qtd = decimal(&b.orig_qty, "origQty")?;
    let qtd_executada = decimal(&b.executed_qty, "executedQty")?;
    if qtd_executada > qtd {
        return Err(format!("executedQty {qtd_executada} > origQty {qtd}"));
    }
    if b.order_id < 0 {
        return Err(format!("orderId {}", b.order_id));
    }
    Ok(OrdemRemota {
        client_order_id: cid.clone(),
        id_externo: b.order_id.to_string(),
        mercado: Mercado::Spot,
        simbolo: simbolo.clone(),
        lado,
        tipo: TipoOrdem::Mercado,
        qtd,
        qtd_executada,
        estado,
    })
}

impl ClienteBinance {
    fn fills(&self, b: &OrdemBruta, ordem: &OrdemRemota) -> Result<Vec<Fill>, String> {
        if b.fills.is_empty() {
            return if ordem.qtd_executada.is_zero() {
                Ok(Vec::new())
            } else {
                Err(format!("executedQty {} sem fills", ordem.qtd_executada))
            };
        }
        let em = b
            .transact_time
            .and_then(DateTime::from_timestamp_millis)
            .ok_or("sem transactTime")?;
        let mut total = Decimal::ZERO;
        let mut fills = Vec::with_capacity(b.fills.len());
        for (i, f) in b.fills.iter().enumerate() {
            let qtd = decimal(&f.qty, "qty").map_err(|m| format!("fill {i}: {m}"))?;
            let preco = decimal(&f.price, "price").map_err(|m| format!("fill {i}: {m}"))?;
            if qtd.is_zero() || preco.is_zero() {
                return Err(format!("fill {i}: quantidade ou preço zero"));
            }
            let comissao =
                decimal(&f.commission, "commission").map_err(|m| format!("fill {i}: {m}"))?;
            if f.commission_asset.is_empty() && !comissao.is_zero() {
                return Err(format!("fill {i}: comissão sem ativo"));
            }
            total += qtd;
            fills.push(Fill {
                venue: VENUE.to_owned(),
                ambiente: self.ambiente(),
                conta: self.conta().to_owned(),
                mercado: Mercado::Spot,
                simbolo: ordem.simbolo.clone(),
                id_ordem: ordem.id_externo.clone(),
                client_order_id: ordem.client_order_id.clone(),
                id_negocio: f.trade_id.to_string(),
                lado: ordem.lado,
                qtd,
                preco,
                comissao,
                ativo_comissao: f.commission_asset.clone(),
                em,
            });
        }
        if total != ordem.qtd_executada {
            return Err(format!(
                "fills somam {total}, executedQty {}",
                ordem.qtd_executada
            ));
        }
        Ok(fills)
    }

    /// Cria uma ordem a mercado no spot com o `client_order_id` do pedido. Chamada uma vez
    /// por intenção: nenhum erro autoriza reenvio. Pedido que o spot não aceita (futuros,
    /// stop, `reduzir_apenas`, quantidade ≤ 0) é recusado sem sair da máquina.
    pub fn criar_ordem(&self, p: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        let local = |m: &str| ErroEnvio::Rejeitada {
            codigo: 0,
            motivo: format!("não enviada: {m}"),
        };
        if p.mercado != Mercado::Spot {
            return Err(local("futuros não implementado (R8)"));
        }
        if p.tipo != TipoOrdem::Mercado {
            return Err(local("no spot, só ordem a mercado"));
        }
        if p.reduzir_apenas {
            return Err(local("reduzir_apenas não existe no spot"));
        }
        if p.qtd <= Decimal::ZERO {
            return Err(local("quantidade deve ser maior que zero"));
        }
        let parametros = [
            ("symbol", nome_binance(&p.simbolo)),
            ("side", lado_binance(p.lado).to_owned()),
            ("type", "MARKET".to_owned()),
            ("quantity", p.qtd.normalize().to_string()),
            ("newClientOrderId", p.client_order_id.como_str().to_owned()),
            ("newOrderRespType", "FULL".to_owned()),
        ];
        let b: OrdemBruta = ler_envio(
            CAMINHO_ORDEM,
            self.assinado(Method::POST, CAMINHO_ORDEM, &parametros),
        )?;
        let inconsistente =
            |m: String| ErroEnvio::ResultadoDesconhecido(format!("aceita, mas inconsistente: {m}"));
        let ordem =
            conferir(&b, &p.simbolo, &p.client_order_id, CampoId::Ordem).map_err(inconsistente)?;
        if ordem.lado != p.lado || ordem.qtd != p.qtd {
            return Err(inconsistente(format!(
                "{:?} {} em vez de {:?} {}",
                ordem.lado, ordem.qtd, p.lado, p.qtd
            )));
        }
        let fills = self.fills(&b, &ordem).map_err(inconsistente)?;
        Ok(RespostaOrdem { ordem, fills })
    }

    /// Procura a ordem pelo `client_order_id`. `Ok(None)` só quando a Binance responde -2013.
    pub fn consultar_ordem_por_client_id(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        let parametros = [
            ("symbol", nome_binance(simbolo)),
            ("origClientOrderId", client_order_id.como_str().to_owned()),
        ];
        let r: Result<OrdemBruta, ErroBinance> = ler_consulta(
            CAMINHO_ORDEM,
            self.assinado(Method::GET, CAMINHO_ORDEM, &parametros),
        );
        let b = match r {
            Ok(b) => b,
            Err(ErroBinance::Recusada {
                codigo: COD_ORDEM_INEXISTENTE,
                ..
            }) => return Ok(None),
            Err(ErroBinance::SimboloDesconhecido(_)) => {
                return Err(ErroConsulta::SimboloDesconhecido(simbolo.clone()));
            }
            Err(e) => return Err(e.into()),
        };
        conferir(&b, simbolo, client_order_id, CampoId::Ordem)
            .map(Some)
            .map_err(|m| ErroConsulta::Indisponivel(format!("resposta inconsistente: {m}")))
    }

    /// Cancela a ordem pelo `client_order_id`. Também não é reenviado sozinho.
    pub fn cancelar_ordem(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio> {
        let parametros = [
            ("symbol", nome_binance(simbolo)),
            ("origClientOrderId", client_order_id.como_str().to_owned()),
        ];
        let b: OrdemBruta = ler_envio(
            CAMINHO_ORDEM,
            self.assinado(Method::DELETE, CAMINHO_ORDEM, &parametros),
        )?;
        let ordem = conferir(&b, simbolo, client_order_id, CampoId::Original).map_err(|m| {
            ErroEnvio::ResultadoDesconhecido(format!("cancelamento aceito, mas inconsistente: {m}"))
        })?;
        Ok(RespostaCancelamento { ordem })
    }
}
