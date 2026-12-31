//! Ordens e negócios de futuros. Caminhos, campos e códigos a conferir (topo de `futuros`).
//!
//! Estados: os mesmos nomes do spot (`NEW` → aberta, `PARTIALLY_FILLED` → parcial, `FILLED` →
//! preenchida, `CANCELED` → cancelada, `REJECTED` → rejeitada, `EXPIRED` e
//! `EXPIRED_IN_MATCH` → expirada). Tipos: `MARKET` e `STOP_MARKET`; um stop já disparado pode
//! vir com `type` `MARKET` e `origType` `STOP_MARKET` (a conferir) e continua sendo stop.
//!
//! Toda ordem lida precisa estar no modo de posição única (`positionSide` ausente ou `BOTH`) e
//! sem `closePosition`; o stop do robô dispara pela marcação (`workingType` `MARK_PRICE`).
//! Resposta que não confere vira `ResultadoDesconhecido` no envio e no cancelamento, e erro de
//! consulta nas leituras.

use autotrade_dominio::{ClientOrderId, DateTime, Decimal, Fill, Mercado, Simbolo, TipoOrdem, Utc};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, OrdemAbertaConta, OrdemRemota, PedidoOrdem,
    RespostaCancelamento, RespostaOrdem,
};
use reqwest::Method;
use serde::Deserialize;

use super::{ClienteFuturos, VENUE_FUTUROS};
use crate::http::{COD_TIMEOUT, ErroBinance, ler_consulta, ler_envio_com};
use crate::nome_binance;
use crate::ordens::{decimal, erro_consulta, estado, lado, lado_binance};

const CAMINHO_ORDEM: &str = "/fapi/v1/order";

/// -2013: a ordem não existe.
const COD_ORDEM_INEXISTENTE: i64 = -2013;

/// -1008: servidor sobrecarregado. No envio, não se sabe se a ordem entrou (a conferir): fica
/// como resultado desconhecido, igual ao -1007.
const COD_SOBRECARGA: i64 = -1008;

/// Máximo de negócios por pedido ao `userTrades` (a conferir).
const LIMITE_NEGOCIOS: usize = 1000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OrdemBruta {
    symbol: String,
    pub(super) order_id: i64,
    client_order_id: String,
    orig_qty: String,
    executed_qty: String,
    status: String,
    #[serde(rename = "type")]
    tipo: String,
    #[serde(default)]
    orig_type: Option<String>,
    side: String,
    #[serde(default)]
    reduce_only: Option<bool>,
    #[serde(default)]
    close_position: bool,
    #[serde(default)]
    stop_price: Option<String>,
    #[serde(default)]
    working_type: Option<String>,
    #[serde(default)]
    position_side: Option<String>,
    #[serde(default)]
    price: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NegocioBruto {
    symbol: String,
    id: i64,
    order_id: i64,
    side: String,
    price: String,
    qty: String,
    realized_pnl: String,
    commission: String,
    commission_asset: String,
    time: i64,
    #[serde(default)]
    position_side: Option<String>,
}

/// Decimal com sinal (PnL, funding, posição).
pub(super) fn decimal_com_sinal(s: &str, campo: &str) -> Result<Decimal, String> {
    s.parse::<Decimal>()
        .map_err(|_| format!("{campo} não é decimal: {s:?}"))
}

/// Modo de posição única: `positionSide` ausente ou `BOTH`.
pub(super) fn posicao_unica(lado_posicao: Option<&str>) -> Result<(), String> {
    match lado_posicao {
        None | Some("BOTH") => Ok(()),
        Some(outro) => Err(format!(
            "positionSide {outro}: só o modo de posição única é suportado"
        )),
    }
}

/// O tipo da ordem do robô: `MARKET` ou `STOP_MARKET` (também o já disparado).
fn tipo_ordem(b: &OrdemBruta) -> Result<TipoOrdem, String> {
    let stop = b.tipo == "STOP_MARKET" || b.orig_type.as_deref() == Some("STOP_MARKET");
    if stop {
        if b.working_type.as_deref() != Some("MARK_PRICE") {
            return Err(format!(
                "stop com workingType {:?}, esperado MARK_PRICE",
                b.working_type
            ));
        }
        let disparo = b
            .stop_price
            .as_deref()
            .ok_or("stop sem stopPrice")
            .and_then(|s| decimal(s, "stopPrice").map_err(|_| "stopPrice inválido"))?;
        if disparo.is_zero() {
            return Err("stop com stopPrice zero".to_owned());
        }
        return Ok(TipoOrdem::StopMercado { disparo });
    }
    if b.tipo == "MARKET" && b.orig_type.as_deref().is_none_or(|t| t == "MARKET") {
        return Ok(TipoOrdem::Mercado);
    }
    Err(format!(
        "tipo {} (origType {:?}) não suportado",
        b.tipo, b.orig_type
    ))
}

/// Monta a ordem conferindo o símbolo, o modo de posição e, se dado, o `clientOrderId`.
fn conferir(
    b: &OrdemBruta,
    simbolo: &Simbolo,
    esperado: Option<&ClientOrderId>,
) -> Result<OrdemRemota, String> {
    let nome = nome_binance(simbolo);
    if b.symbol != nome {
        return Err(format!("símbolo {} em vez de {nome}", b.symbol));
    }
    let cid = match esperado {
        Some(e) if b.client_order_id == e.como_str() => e.clone(),
        Some(e) => {
            return Err(format!(
                "clientOrderId {:?} em vez de {:?}",
                b.client_order_id,
                e.como_str()
            ));
        }
        None => ClientOrderId::novo(b.client_order_id.as_str())
            .map_err(|_| format!("clientOrderId inválido: {:?}", b.client_order_id))?,
    };
    posicao_unica(b.position_side.as_deref())?;
    if b.close_position {
        return Err(format!(
            "ordem {} com closePosition: o robô não usa",
            cid.como_str()
        ));
    }
    let tipo = tipo_ordem(b).map_err(|m| format!("ordem {}: {m}", cid.como_str()))?;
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
        client_order_id: cid,
        id_externo: b.order_id.to_string(),
        mercado: Mercado::Futuros,
        simbolo: simbolo.clone(),
        lado,
        tipo,
        qtd,
        qtd_executada,
        estado,
    })
}

/// Ordem aberta de qualquer tipo e origem, só para o alerta de ordem manual.
fn aberta_da_conta(b: &OrdemBruta, simbolo: &Simbolo) -> Result<OrdemAbertaConta, String> {
    let nome = nome_binance(simbolo);
    if b.symbol != nome {
        return Err(format!("símbolo {} em vez de {nome}", b.symbol));
    }
    let lado = lado(&b.side).ok_or_else(|| format!("lado {:?}", b.side))?;
    let qtd = decimal(&b.orig_qty, "origQty")?;
    let qtd_executada = decimal(&b.executed_qty, "executedQty")?;
    let preco = match &b.price {
        Some(p) => Some(decimal(p, "price")?).filter(|v| *v > Decimal::ZERO),
        None => None,
    };
    Ok(OrdemAbertaConta {
        client_order_id: b.client_order_id.clone(),
        id_externo: b.order_id.to_string(),
        simbolo: simbolo.clone(),
        lado,
        tipo: b.tipo.clone(),
        qtd,
        qtd_executada,
        preco,
    })
}

fn inconsistente(m: String) -> ErroEnvio {
    ErroEnvio::ResultadoDesconhecido(format!("aceita, mas inconsistente: {m}"))
}

impl ClienteFuturos {
    fn fill(
        &self,
        simbolo: &Simbolo,
        cid: &ClientOrderId,
        b: &NegocioBruto,
    ) -> Result<Fill, String> {
        let ctx = |m: String| format!("negócio {}: {m}", b.id);
        if b.symbol != nome_binance(simbolo) {
            return Err(ctx(format!("de {}", b.symbol)));
        }
        posicao_unica(b.position_side.as_deref()).map_err(ctx)?;
        let qtd = decimal(&b.qty, "qty").map_err(ctx)?;
        let preco = decimal(&b.price, "price").map_err(ctx)?;
        let comissao = decimal(&b.commission, "commission").map_err(ctx)?;
        if qtd.is_zero() || preco.is_zero() {
            return Err(ctx("quantidade ou preço zero".to_owned()));
        }
        if b.commission_asset.is_empty() && !comissao.is_zero() {
            return Err(ctx("comissão sem ativo".to_owned()));
        }
        Ok(Fill {
            venue: VENUE_FUTUROS.to_owned(),
            ambiente: self.ambiente(),
            conta: self.conta().to_owned(),
            mercado: Mercado::Futuros,
            simbolo: simbolo.clone(),
            id_ordem: b.order_id.to_string(),
            client_order_id: cid.clone(),
            id_negocio: b.id.to_string(),
            lado: lado(&b.side).ok_or_else(|| ctx(format!("lado {:?}", b.side)))?,
            qtd,
            preco,
            comissao,
            ativo_comissao: b.commission_asset.clone(),
            pnl_realizado: decimal_com_sinal(&b.realized_pnl, "realizedPnl").map_err(ctx)?,
            em: DateTime::from_timestamp_millis(b.time)
                .ok_or_else(|| ctx(format!("time {}", b.time)))?,
        })
    }

    /// `GET /fapi/v1/userTrades`, em ordem de id e sem repetidos.
    fn negocios_brutos(
        &self,
        simbolo: &Simbolo,
        parametros: &[(&str, String)],
    ) -> Result<Vec<NegocioBruto>, ErroConsulta> {
        let caminho = "/fapi/v1/userTrades";
        let mut todos = vec![("symbol", nome_binance(simbolo))];
        todos.extend_from_slice(parametros);
        let mut brutos: Vec<NegocioBruto> =
            ler_consulta(caminho, self.cli.assinado(Method::GET, caminho, &todos))
                .map_err(|e| erro_consulta(e, simbolo))?;
        brutos.sort_by_key(|b| b.id);
        if brutos.windows(2).any(|w| w[0].id == w[1].id) {
            return Err(ErroConsulta::Indisponivel(
                "userTrades: negócio repetido".to_owned(),
            ));
        }
        Ok(brutos)
    }

    /// Os fills de uma ordem recém-aceita (`userTrades?orderId=`). Precisam somar a quantidade
    /// executada.
    fn fills_da_ordem(&self, ordem: &OrdemRemota, order_id: i64) -> Result<Vec<Fill>, String> {
        let brutos = self
            .negocios_brutos(&ordem.simbolo, &[("orderId", order_id.to_string())])
            .map_err(|e| format!("fills não lidos: {e}"))?;
        let mut fills = Vec::with_capacity(brutos.len());
        for b in &brutos {
            if b.order_id != order_id {
                return Err(format!("negócio {} da ordem {}", b.id, b.order_id));
            }
            fills.push(self.fill(&ordem.simbolo, &ordem.client_order_id, b)?);
        }
        let total: Decimal = fills.iter().map(|f| f.qtd).sum();
        if total != ordem.qtd_executada {
            return Err(format!(
                "fills somam {total}, executedQty {}",
                ordem.qtd_executada
            ));
        }
        if fills.iter().any(|f| f.lado != ordem.lado) {
            return Err("fill do lado oposto ao da ordem".to_owned());
        }
        Ok(fills)
    }

    /// Envia a ordem como veio, sem conferir filtros (isso é de `criar_ordem`).
    pub(super) fn enviar_ordem(&self, p: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        let nome = nome_binance(&p.simbolo);
        let mut parametros = vec![
            ("symbol", nome.clone()),
            ("side", lado_binance(p.lado).to_owned()),
        ];
        match p.tipo {
            TipoOrdem::Mercado => parametros.push(("type", "MARKET".to_owned())),
            TipoOrdem::StopMercado { disparo } => {
                parametros.push(("type", "STOP_MARKET".to_owned()));
                parametros.push(("stopPrice", disparo.normalize().to_string()));
                parametros.push(("workingType", "MARK_PRICE".to_owned()));
            }
        }
        parametros.push(("quantity", p.qtd.normalize().to_string()));
        if p.reduzir_apenas {
            parametros.push(("reduceOnly", "true".to_owned()));
        }
        parametros.push(("newClientOrderId", p.client_order_id.como_str().to_owned()));
        parametros.push(("newOrderRespType", "RESULT".to_owned()));
        let b: OrdemBruta = ler_envio_com(
            CAMINHO_ORDEM,
            self.cli.assinado(Method::POST, CAMINHO_ORDEM, &parametros),
            &[COD_TIMEOUT, COD_SOBRECARGA],
        )?;
        let ordem = conferir(&b, &p.simbolo, Some(&p.client_order_id)).map_err(inconsistente)?;
        self.cli
            .guardar_id(&nome, b.order_id, &ordem.client_order_id);
        if ordem.lado != p.lado || ordem.qtd != p.qtd || ordem.tipo != p.tipo {
            return Err(inconsistente(format!(
                "{:?} {:?} {} em vez de {:?} {:?} {}",
                ordem.lado, ordem.tipo, ordem.qtd, p.lado, p.tipo, p.qtd
            )));
        }
        if b.reduce_only != Some(p.reduzir_apenas) {
            return Err(inconsistente(format!(
                "reduceOnly {:?} em vez de {}",
                b.reduce_only, p.reduzir_apenas
            )));
        }
        let fills = if ordem.qtd_executada.is_zero() {
            Vec::new()
        } else {
            self.fills_da_ordem(&ordem, b.order_id)
                .map_err(inconsistente)?
        };
        Ok(RespostaOrdem { ordem, fills })
    }

    /// Procura a ordem pelo `client_order_id`. `Ok(None)` só com -2013.
    pub(super) fn consultar_ordem(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<Option<OrdemRemota>, ErroConsulta> {
        let nome = nome_binance(simbolo);
        let parametros = [
            ("symbol", nome.clone()),
            ("origClientOrderId", client_order_id.como_str().to_owned()),
        ];
        let r: Result<OrdemBruta, ErroBinance> = ler_consulta(
            CAMINHO_ORDEM,
            self.cli.assinado(Method::GET, CAMINHO_ORDEM, &parametros),
        );
        let b = match r {
            Ok(b) => b,
            Err(ErroBinance::Recusada {
                codigo: COD_ORDEM_INEXISTENTE,
                ..
            }) => return Ok(None),
            Err(e) => return Err(erro_consulta(e, simbolo)),
        };
        let o = conferir(&b, simbolo, Some(client_order_id))
            .map_err(|m| ErroConsulta::Indisponivel(format!("resposta inconsistente: {m}")))?;
        self.cli.guardar_id(&nome, b.order_id, &o.client_order_id);
        Ok(Some(o))
    }

    /// Cancela **só** a ordem do `client_order_id` (`DELETE /fapi/v1/order` com
    /// `origClientOrderId`). Nunca cancela por símbolo; não é reenviado sozinho.
    pub(super) fn cancelar(
        &self,
        simbolo: &Simbolo,
        client_order_id: &ClientOrderId,
    ) -> Result<RespostaCancelamento, ErroEnvio> {
        let parametros = [
            ("symbol", nome_binance(simbolo)),
            ("origClientOrderId", client_order_id.como_str().to_owned()),
        ];
        let b: OrdemBruta = ler_envio_com(
            CAMINHO_ORDEM,
            self.cli
                .assinado(Method::DELETE, CAMINHO_ORDEM, &parametros),
            &[COD_TIMEOUT, COD_SOBRECARGA],
        )?;
        let ordem = conferir(&b, simbolo, Some(client_order_id)).map_err(|m| {
            ErroEnvio::ResultadoDesconhecido(format!("cancelamento aceito, mas inconsistente: {m}"))
        })?;
        Ok(RespostaCancelamento { ordem })
    }

    /// `GET /fapi/v1/openOrders?symbol=`, sem conversão.
    fn brutas_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemBruta>, ErroConsulta> {
        let caminho = "/fapi/v1/openOrders";
        ler_consulta(
            caminho,
            self.cli
                .assinado(Method::GET, caminho, &[("symbol", nome_binance(simbolo))]),
        )
        .map_err(|e| erro_consulta(e, simbolo))
    }

    /// Ordens vivas do símbolo. Uma de tipo que o robô não usa torna a resposta um erro, como
    /// no spot.
    pub(super) fn ordens_abertas_do(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        let nome = nome_binance(simbolo);
        let mut ordens = Vec::new();
        for b in &self.brutas_abertas(simbolo)? {
            let o = conferir(b, simbolo, None)
                .map_err(|m| ErroConsulta::Indisponivel(format!("ordens abertas: {m}")))?;
            if !o.estado.viva() {
                return Err(ErroConsulta::Indisponivel(format!(
                    "ordens abertas: {} em {:?}",
                    o.client_order_id.como_str(),
                    o.estado
                )));
            }
            self.cli.guardar_id(&nome, b.order_id, &o.client_order_id);
            ordens.push(o);
        }
        Ok(ordens)
    }

    /// Todas as ordens vivas do símbolo, de qualquer tipo, só para o alerta de ordem manual.
    pub(super) fn ordens_abertas_da_conta_do(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemAbertaConta>, ErroConsulta> {
        let nome = nome_binance(simbolo);
        let mut ordens = Vec::new();
        for b in &self.brutas_abertas(simbolo)? {
            let o = aberta_da_conta(b, simbolo)
                .map_err(|m| ErroConsulta::Indisponivel(format!("ordens abertas: {m}")))?;
            if let Ok(cid) = ClientOrderId::novo(b.client_order_id.as_str())
                && b.order_id >= 0
            {
                self.cli.guardar_id(&nome, b.order_id, &cid);
            }
            ordens.push(o);
        }
        Ok(ordens)
    }

    /// O `clientOrderId` pelo `orderId`: do cache, ou de `GET /fapi/v1/order?orderId=`.
    fn client_id_da_ordem(
        &self,
        simbolo: &Simbolo,
        order_id: i64,
    ) -> Result<ClientOrderId, ErroConsulta> {
        let nome = nome_binance(simbolo);
        if let Some(cid) = self.cli.id_em_cache(&nome, order_id) {
            return Ok(cid);
        }
        let parametros = [("symbol", nome.clone()), ("orderId", order_id.to_string())];
        let b: OrdemBruta = ler_consulta(
            CAMINHO_ORDEM,
            self.cli.assinado(Method::GET, CAMINHO_ORDEM, &parametros),
        )
        .map_err(|e| erro_consulta(e, simbolo))?;
        if b.order_id != order_id {
            return Err(ErroConsulta::Indisponivel(format!(
                "pedida a ordem {order_id}, veio {}",
                b.order_id
            )));
        }
        let o = conferir(&b, simbolo, None)
            .map_err(|m| ErroConsulta::Indisponivel(format!("ordem {order_id}: {m}")))?;
        self.cli.guardar_id(&nome, order_id, &o.client_order_id);
        Ok(o.client_order_id)
    }

    /// Negócios do símbolo depois do cursor, em ordem de id: `fromId = id + 1` e descarte de
    /// qualquer id ≤ `id`, como no spot.
    pub(super) fn negocios_do(
        &self,
        simbolo: &Simbolo,
        desde: &Cursor,
    ) -> Result<Vec<Fill>, ErroConsulta> {
        let depois_de: Option<i64> = match desde {
            Cursor::Inicio => None,
            Cursor::AposNegocio(id) => Some(
                id.parse::<i64>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or_else(|| ErroConsulta::CursorInvalido(id.clone()))?,
            ),
        };
        let mut brutos = self.negocios_brutos(
            simbolo,
            &[
                ("fromId", depois_de.map_or(0, |n| n + 1).to_string()),
                ("limit", LIMITE_NEGOCIOS.to_string()),
            ],
        )?;
        brutos.retain(|b| depois_de.is_none_or(|d| b.id > d));
        let mut fills = Vec::with_capacity(brutos.len());
        for b in &brutos {
            let cid = self.client_id_da_ordem(simbolo, b.order_id)?;
            fills.push(
                self.fill(simbolo, &cid, b)
                    .map_err(|m| ErroConsulta::Indisponivel(format!("userTrades: {m}")))?,
            );
        }
        Ok(fills)
    }
}

/// Instante em ms para os parâmetros `startTime`.
pub(super) fn ms(t: DateTime<Utc>) -> String {
    t.timestamp_millis().to_string()
}
