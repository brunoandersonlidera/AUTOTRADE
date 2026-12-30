//! Ordens e conta no spot (documentação conferida em 30/12/2026: trading-endpoints,
//! account-endpoints, market-data-endpoints, enums e errors):
//!
//! - `POST /api/v3/order` (peso 1): `MARKET` com `quantity` (ativo base), `newClientOrderId` da
//!   intenção e `newOrderRespType=FULL`, que traz os `fills` (price, qty, commission,
//!   commissionAsset, tradeId);
//! - `GET /api/v3/order` (peso 4) com `origClientOrderId` ou `orderId`; -2013 "Order does not
//!   exist." = a corretora não conhece a ordem;
//! - `DELETE /api/v3/order` (peso 1) com `origClientOrderId`;
//! - `GET /api/v3/openOrders` (peso 6 com `symbol`);
//! - `GET /api/v3/myTrades` (peso 20; `fromId` "TradeId to fetch from", `limit` até 1000). A
//!   resposta não traz o `clientOrderId`: ele vem do cache (ordens criadas ou consultadas por
//!   este cliente) ou de um `GET /api/v3/order?orderId=`;
//! - `GET /api/v3/account` (peso 20) com `omitZeroBalances=true`;
//! - `GET /api/v3/avgPrice` (peso 2): o preço médio que a Binance usa no filtro nocional de
//!   ordem a mercado.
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

use autotrade_dominio::{
    ClientOrderId, DateTime, Decimal, Fill, LadoOrdem, Mercado, Simbolo, TipoOrdem,
};
use autotrade_exchange::{
    Cursor, ErroConsulta, ErroEnvio, EstadoRemoto, OrdemAbertaConta, OrdemRemota, PedidoOrdem,
    RespostaCancelamento, RespostaOrdem, Saldo,
};
use reqwest::Method;
use serde::Deserialize;

use crate::http::{ClienteBinance, ErroBinance, ler_consulta, ler_envio};
use crate::nome_binance;

/// Nome da corretora nos fills e no armazenamento.
pub const VENUE: &str = "binance";

/// -2013: a ordem não existe.
const COD_ORDEM_INEXISTENTE: i64 = -2013;

/// Máximo de negócios por pedido ao `myTrades`.
const LIMITE_NEGOCIOS: usize = 1000;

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
    /// Preço limite; `"0.00000000"` em ordem a mercado.
    #[serde(default)]
    price: Option<String>,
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NegocioBruto {
    symbol: String,
    id: i64,
    order_id: i64,
    price: String,
    qty: String,
    commission: String,
    commission_asset: String,
    time: i64,
    is_buyer: bool,
}

#[derive(Deserialize)]
struct ContaBruta {
    balances: Vec<SaldoBruto>,
}

#[derive(Deserialize)]
struct SaldoBruto {
    asset: String,
    free: String,
    locked: String,
}

#[derive(Deserialize)]
struct PrecoMedio {
    price: String,
}

/// `GET /api/v3/ticker/price?symbol=` (peso 2; doc conferida em 30/12/2026).
#[derive(Deserialize)]
struct PrecoTicker {
    symbol: String,
    price: String,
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

/// Monta a ordem conferindo o símbolo e, se dado, o `clientOrderId` esperado.
fn conferir(
    b: &OrdemBruta,
    simbolo: &Simbolo,
    esperado: Option<&ClientOrderId>,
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
    let cid = match (esperado, id_resposta) {
        (Some(e), Some(r)) if r == e.como_str() => e.clone(),
        (None, Some(r)) => {
            ClientOrderId::novo(r).map_err(|_| format!("clientOrderId inválido: {r:?}"))?
        }
        (e, r) => {
            return Err(format!(
                "clientOrderId {r:?} em vez de {:?}",
                e.map(ClientOrderId::como_str)
            ));
        }
    };
    if b.tipo != "MARKET" {
        return Err(format!(
            "ordem {} do tipo {}: tipo não suportado",
            cid.como_str(),
            b.tipo
        ));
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
        client_order_id: cid,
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

/// Ordem aberta de qualquer tipo, para o alerta de ordem manual (R7b.D2): confere o símbolo,
/// o lado e os números; o client id e o tipo ficam como vieram.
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

/// Erro de consulta com o símbolo conhecido.
pub(crate) fn erro_consulta(e: ErroBinance, simbolo: &Simbolo) -> ErroConsulta {
    match e {
        ErroBinance::SimboloDesconhecido(_) => ErroConsulta::SimboloDesconhecido(simbolo.clone()),
        outro => outro.into(),
    }
}

/// Um negócio, já lido, antes de virar [`Fill`].
struct Negocio<'a> {
    trade_id: i64,
    lado: LadoOrdem,
    qtd: Decimal,
    preco: Decimal,
    comissao: Decimal,
    ativo_comissao: &'a str,
    em: DateTime<autotrade_dominio::Utc>,
}

impl ClienteBinance {
    fn fill(
        &self,
        simbolo: &Simbolo,
        order_id: i64,
        cid: &ClientOrderId,
        n: Negocio<'_>,
    ) -> Result<Fill, String> {
        let Negocio {
            trade_id,
            lado,
            qtd,
            preco,
            comissao,
            ativo_comissao,
            em,
        } = n;
        if qtd.is_zero() || preco.is_zero() {
            return Err(format!("negócio {trade_id}: quantidade ou preço zero"));
        }
        if ativo_comissao.is_empty() && !comissao.is_zero() {
            return Err(format!("negócio {trade_id}: comissão sem ativo"));
        }
        Ok(Fill {
            venue: VENUE.to_owned(),
            ambiente: self.ambiente(),
            conta: self.conta().to_owned(),
            mercado: Mercado::Spot,
            simbolo: simbolo.clone(),
            id_ordem: order_id.to_string(),
            client_order_id: cid.clone(),
            id_negocio: trade_id.to_string(),
            lado,
            qtd,
            preco,
            comissao,
            ativo_comissao: ativo_comissao.to_owned(),
            pnl_realizado: Decimal::ZERO,
            em,
        })
    }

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
        for f in &b.fills {
            let ctx = |m: String| format!("fill {}: {m}", f.trade_id);
            let qtd = decimal(&f.qty, "qty").map_err(ctx)?;
            let preco = decimal(&f.price, "price").map_err(ctx)?;
            let comissao = decimal(&f.commission, "commission").map_err(ctx)?;
            total += qtd;
            fills.push(self.fill(
                &ordem.simbolo,
                b.order_id,
                &ordem.client_order_id,
                Negocio {
                    trade_id: f.trade_id,
                    lado: ordem.lado,
                    qtd,
                    preco,
                    comissao,
                    ativo_comissao: &f.commission_asset,
                    em,
                },
            )?);
        }
        if total != ordem.qtd_executada {
            return Err(format!(
                "fills somam {total}, executedQty {}",
                ordem.qtd_executada
            ));
        }
        Ok(fills)
    }

    /// Envia a ordem a mercado como veio, sem conferir os filtros (isso é de
    /// `Exchange::criar_ordem`, em `adaptador.rs`). Pedido que o spot não aceita (futuros,
    /// stop, `reduzir_apenas`, quantidade ≤ 0) é recusado sem sair da máquina.
    pub(crate) fn enviar_ordem(&self, p: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio> {
        if let Some(m) = recusa_local(p) {
            return Err(nao_enviada(m));
        }
        let nome = nome_binance(&p.simbolo);
        let parametros = [
            ("symbol", nome.clone()),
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
        let ordem = conferir(&b, &p.simbolo, Some(&p.client_order_id), CampoId::Ordem)
            .map_err(inconsistente)?;
        self.guardar_id(&nome, b.order_id, &ordem.client_order_id);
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
    pub(crate) fn consultar_ordem(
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
            self.assinado(Method::GET, CAMINHO_ORDEM, &parametros),
        );
        let b = match r {
            Ok(b) => b,
            Err(ErroBinance::Recusada {
                codigo: COD_ORDEM_INEXISTENTE,
                ..
            }) => return Ok(None),
            Err(e) => return Err(erro_consulta(e, simbolo)),
        };
        let o = conferir(&b, simbolo, Some(client_order_id), CampoId::Ordem)
            .map_err(|m| ErroConsulta::Indisponivel(format!("resposta inconsistente: {m}")))?;
        self.guardar_id(&nome, b.order_id, &o.client_order_id);
        Ok(Some(o))
    }

    /// Cancela a ordem pelo `client_order_id`. Também não é reenviado sozinho.
    pub(crate) fn cancelar(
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
        let ordem =
            conferir(&b, simbolo, Some(client_order_id), CampoId::Original).map_err(|m| {
                ErroEnvio::ResultadoDesconhecido(format!(
                    "cancelamento aceito, mas inconsistente: {m}"
                ))
            })?;
        Ok(RespostaCancelamento { ordem })
    }

    /// Ordens vivas do símbolo. Uma ordem de tipo que este robô não usa (uma `LIMIT` aberta à
    /// mão, por exemplo) torna a resposta um erro em vez de sumir da lista.
    pub(crate) fn ordens_abertas_do(
        &self,
        simbolo: &Simbolo,
    ) -> Result<Vec<OrdemRemota>, ErroConsulta> {
        let nome = nome_binance(simbolo);
        let brutas = self.brutas_abertas(simbolo)?;
        let mut ordens = Vec::with_capacity(brutas.len());
        for b in &brutas {
            let o = conferir(b, simbolo, None, CampoId::Ordem)
                .map_err(|m| ErroConsulta::Indisponivel(format!("ordens abertas: {m}")))?;
            if !o.estado.viva() {
                return Err(ErroConsulta::Indisponivel(format!(
                    "ordens abertas: {} em {:?}",
                    o.client_order_id.como_str(),
                    o.estado
                )));
            }
            self.guardar_id(&nome, b.order_id, &o.client_order_id);
            ordens.push(o);
        }
        Ok(ordens)
    }

    /// `GET /api/v3/openOrders?symbol=` (peso 6), sem conversão.
    fn brutas_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemBruta>, ErroConsulta> {
        let caminho = "/api/v3/openOrders";
        ler_consulta(
            caminho,
            self.assinado(Method::GET, caminho, &[("symbol", nome_binance(simbolo))]),
        )
        .map_err(|e| erro_consulta(e, simbolo))
    }

    /// Todas as ordens vivas do símbolo, de qualquer tipo (R7b.D2), só para o alerta de ordem
    /// manual aberta. O `clientOrderId` válido entra no cache dos negócios.
    pub(crate) fn ordens_abertas_da_conta_do(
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
                self.guardar_id(&nome, b.order_id, &cid);
            }
            ordens.push(o);
        }
        Ok(ordens)
    }

    /// O `clientOrderId` de uma ordem pelo `orderId`: do cache, ou de `GET /api/v3/order`.
    fn client_id_da_ordem(
        &self,
        simbolo: &Simbolo,
        order_id: i64,
    ) -> Result<ClientOrderId, ErroConsulta> {
        let nome = nome_binance(simbolo);
        if let Some(cid) = self.id_em_cache(&nome, order_id) {
            return Ok(cid);
        }
        let parametros = [("symbol", nome.clone()), ("orderId", order_id.to_string())];
        let b: OrdemBruta = ler_consulta(
            CAMINHO_ORDEM,
            self.assinado(Method::GET, CAMINHO_ORDEM, &parametros),
        )
        .map_err(|e| erro_consulta(e, simbolo))?;
        if b.order_id != order_id {
            return Err(ErroConsulta::Indisponivel(format!(
                "pedida a ordem {order_id}, veio {}",
                b.order_id
            )));
        }
        let o = conferir(&b, simbolo, None, CampoId::Ordem)
            .map_err(|m| ErroConsulta::Indisponivel(format!("ordem {order_id}: {m}")))?;
        self.guardar_id(&nome, order_id, &o.client_order_id);
        Ok(o.client_order_id)
    }

    /// Negócios do símbolo depois do cursor, em ordem de id. `AposNegocio(id)` pede
    /// `fromId = id + 1` e ainda descarta qualquer negócio com id ≤ `id` (a documentação não
    /// diz a ordem da resposta, e o `fromId` é inclusivo).
    pub(crate) fn negocios_do(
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
        let caminho = "/api/v3/myTrades";
        let nome = nome_binance(simbolo);
        let parametros = [
            ("symbol", nome.clone()),
            ("fromId", depois_de.map_or(0, |n| n + 1).to_string()),
            ("limit", LIMITE_NEGOCIOS.to_string()),
        ];
        let mut brutos: Vec<NegocioBruto> =
            ler_consulta(caminho, self.assinado(Method::GET, caminho, &parametros))
                .map_err(|e| erro_consulta(e, simbolo))?;
        let invalida = |m: String| ErroConsulta::Indisponivel(format!("myTrades: {m}"));
        brutos.sort_by_key(|b| b.id);
        if brutos.windows(2).any(|w| w[0].id == w[1].id) {
            return Err(invalida("negócio repetido".to_owned()));
        }
        brutos.retain(|b| depois_de.is_none_or(|d| b.id > d));
        let mut fills = Vec::with_capacity(brutos.len());
        for b in &brutos {
            if b.symbol != nome {
                return Err(invalida(format!("negócio {} de {}", b.id, b.symbol)));
            }
            let cid = self.client_id_da_ordem(simbolo, b.order_id)?;
            let lado = if b.is_buyer {
                LadoOrdem::Compra
            } else {
                LadoOrdem::Venda
            };
            let ctx = |m: String| invalida(format!("negócio {}: {m}", b.id));
            let em = DateTime::from_timestamp_millis(b.time)
                .ok_or_else(|| ctx(format!("time {}", b.time)))?;
            let n = Negocio {
                trade_id: b.id,
                lado,
                qtd: decimal(&b.qty, "qty").map_err(ctx)?,
                preco: decimal(&b.price, "price").map_err(ctx)?,
                comissao: decimal(&b.commission, "commission").map_err(ctx)?,
                ativo_comissao: &b.commission_asset,
                em,
            };
            let f = self.fill(simbolo, b.order_id, &cid, n).map_err(invalida)?;
            fills.push(f);
        }
        Ok(fills)
    }

    /// Saldos diferentes de zero (`omitZeroBalances=true`).
    pub(crate) fn saldos_da_conta(&self) -> Result<Vec<Saldo>, ErroConsulta> {
        let caminho = "/api/v3/account";
        let conta: ContaBruta = ler_consulta(
            caminho,
            self.assinado(
                Method::GET,
                caminho,
                &[("omitZeroBalances", "true".to_owned())],
            ),
        )
        .map_err(ErroConsulta::from)?;
        conta
            .balances
            .into_iter()
            .map(|s| {
                Ok(Saldo {
                    livre: decimal(&s.free, "free")
                        .map_err(|m| ErroConsulta::Indisponivel(format!("{}: {m}", s.asset)))?,
                    bloqueado: decimal(&s.locked, "locked")
                        .map_err(|m| ErroConsulta::Indisponivel(format!("{}: {m}", s.asset)))?,
                    ativo: s.asset,
                })
            })
            .collect()
    }

    /// Preço médio que a Binance usa no filtro nocional de ordem a mercado.
    pub fn preco_medio(&self, simbolo: &Simbolo) -> Result<Decimal, ErroBinance> {
        let p: PrecoMedio = self.get("/api/v3/avgPrice", &[("symbol", nome_binance(simbolo))])?;
        p.price
            .parse::<Decimal>()
            .ok()
            .filter(|d| *d > Decimal::ZERO)
            .ok_or_else(|| ErroBinance::RespostaInvalida(format!("avgPrice {:?}", p.price)))
    }

    /// Último preço negociado (`GET /api/v3/ticker/price`, peso 2). Resposta de outro símbolo
    /// ou preço que não é positivo é inválida.
    pub fn ultimo_preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroBinance> {
        let nome = nome_binance(simbolo);
        let p: PrecoTicker = self.get("/api/v3/ticker/price", &[("symbol", nome.clone())])?;
        if p.symbol != nome {
            return Err(ErroBinance::RespostaInvalida(format!(
                "ticker/price de {} pedido para {nome}",
                p.symbol
            )));
        }
        p.price
            .parse::<Decimal>()
            .ok()
            .filter(|d| *d > Decimal::ZERO)
            .ok_or_else(|| ErroBinance::RespostaInvalida(format!("ticker/price {:?}", p.price)))
    }
}

/// Motivo de um pedido não poder ir ao spot, sem consultar nada.
pub(crate) fn recusa_local(p: &PedidoOrdem) -> Option<&'static str> {
    if p.mercado != Mercado::Spot {
        Some("futuros não implementado (R8)")
    } else if p.tipo != TipoOrdem::Mercado {
        Some("no spot, só ordem a mercado")
    } else if p.reduzir_apenas {
        Some("reduzir_apenas não existe no spot")
    } else if p.qtd <= Decimal::ZERO {
        Some("quantidade deve ser maior que zero")
    } else {
        None
    }
}

pub(crate) fn nao_enviada(m: impl std::fmt::Display) -> ErroEnvio {
    ErroEnvio::Rejeitada {
        codigo: 0,
        motivo: format!("não enviada: {m}"),
    }
}
