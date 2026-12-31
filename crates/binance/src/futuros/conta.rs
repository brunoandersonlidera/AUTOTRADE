//! Conta de futuros: carteira, marcação, posição, preparação do contrato e funding. Caminhos,
//! campos, pesos e sinais a conferir (topo de `futuros`).
//!
//! - **Carteira** (`GET /fapi/v2/balance`): `balance` é o saldo da carteira, que se supõe já
//!   conter a margem em uso e **não** conter o PnL não realizado (a conferir). O [`Saldo`] fica
//!   com `livre = availableBalance` (limitado a `[0, balance]`) e `bloqueado = balance − livre`,
//!   de modo que `livre + bloqueado = balance`: o motor soma o PnL à marcação por fora, sem
//!   contar duas vezes.
//! - **Posição** (`GET /fapi/v2/positionRisk?symbol=`): uma linha, `positionSide` `BOTH`;
//!   `positionAmt` com sinal. Resposta sem a linha do símbolo é erro, nunca "sem posição".
//! - **Preparação**: recusa a conta em modo de posição dupla (`dualSidePosition`); pede
//!   `ISOLATED` e a alavancagem pedida, sem nunca pedir outra; depois lê no `positionRisk` o
//!   que a corretora ficou usando. Uma recusa da Binance a qualquer dos dois pedidos (como o
//!   -4046, "não precisa mudar", ou a margem que não muda com posição aberta) não interrompe: o
//!   que vale é a leitura final, que o motor confere. Falha de rede, 5xx e 429 interrompem.
//! - **Funding** (`GET /fapi/v1/income?incomeType=FUNDING_FEE`): `income` com sinal, negativo
//!   quando a conta paga (a conferir); id `tranId`.

use autotrade_dominio::{DateTime, Decimal, Funding, Simbolo, Utc};
use autotrade_exchange::{ErroConsulta, PosicaoCorretora, PreparoFuturos, Saldo};
use reqwest::Method;
use serde::Deserialize;
use serde_json::Value;

use super::ordens::{decimal_com_sinal, ms, posicao_unica};
use super::{ClienteFuturos, VENUE_FUTUROS};
use crate::http::{ErroBinance, ler_consulta};
use crate::nome_binance;
use crate::ordens::{decimal, erro_consulta};

/// Máximo de lançamentos por pedido ao `income` (a conferir).
const LIMITE_RENDAS: usize = 1000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaldoBruto {
    asset: String,
    balance: String,
    available_balance: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarcacaoBruta {
    symbol: String,
    mark_price: String,
}

#[derive(Deserialize)]
struct PrecoBruto {
    symbol: String,
    price: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PosicaoBruta {
    symbol: String,
    position_amt: String,
    entry_price: String,
    leverage: String,
    margin_type: String,
    #[serde(default)]
    position_side: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModoPosicao {
    dual_side_position: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RendaBruta {
    symbol: String,
    income_type: String,
    income: String,
    asset: String,
    time: i64,
    tran_id: i64,
}

/// A posição e a configuração do contrato, como o `positionRisk` mostra.
pub(super) struct PosicaoLida {
    pub(super) posicao: PosicaoCorretora,
    pub(super) preparo: PreparoFuturos,
}

fn invalida(m: String) -> ErroConsulta {
    ErroConsulta::Indisponivel(format!("resposta inconsistente: {m}"))
}

impl ClienteFuturos {
    /// Saldos da carteira de futuros, sem os zerados.
    pub(super) fn saldos_da_carteira(&self) -> Result<Vec<Saldo>, ErroConsulta> {
        let caminho = "/fapi/v2/balance";
        let brutos: Vec<SaldoBruto> =
            ler_consulta(caminho, self.cli.assinado(Method::GET, caminho, &[]))
                .map_err(ErroConsulta::from)?;
        let mut saldos = Vec::new();
        for s in brutos {
            let ctx = |m: String| invalida(format!("balance {}: {m}", s.asset));
            let carteira = decimal(&s.balance, "balance").map_err(ctx)?;
            let disponivel =
                decimal_com_sinal(&s.available_balance, "availableBalance").map_err(ctx)?;
            let livre = disponivel.clamp(Decimal::ZERO, carteira);
            if carteira.is_zero() {
                continue;
            }
            saldos.push(Saldo {
                ativo: s.asset,
                livre,
                bloqueado: carteira - livre,
            });
        }
        Ok(saldos)
    }

    /// Preço de marcação (`GET /fapi/v1/premiumIndex?symbol=`).
    pub(super) fn marcacao(&self, simbolo: &Simbolo) -> Result<Decimal, ErroBinance> {
        let nome = nome_binance(simbolo);
        let m: MarcacaoBruta = self
            .cli
            .get("/fapi/v1/premiumIndex", &[("symbol", nome.clone())])?;
        if m.symbol != nome {
            return Err(ErroBinance::RespostaInvalida(format!(
                "premiumIndex de {} pedido para {nome}",
                m.symbol
            )));
        }
        m.mark_price
            .parse::<Decimal>()
            .ok()
            .filter(|d| *d > Decimal::ZERO)
            .ok_or_else(|| ErroBinance::RespostaInvalida(format!("markPrice {:?}", m.mark_price)))
    }

    /// Último preço negociado (`GET /fapi/v1/ticker/price?symbol=`).
    pub fn ultimo_preco(&self, simbolo: &Simbolo) -> Result<Decimal, ErroBinance> {
        let nome = nome_binance(simbolo);
        let p: PrecoBruto = self
            .cli
            .get("/fapi/v1/ticker/price", &[("symbol", nome.clone())])?;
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

    /// Posição e configuração do contrato (`GET /fapi/v2/positionRisk?symbol=`).
    pub(super) fn posicao(&self, simbolo: &Simbolo) -> Result<PosicaoLida, ErroConsulta> {
        let caminho = "/fapi/v2/positionRisk";
        let nome = nome_binance(simbolo);
        let brutas: Vec<PosicaoBruta> = ler_consulta(
            caminho,
            self.cli
                .assinado(Method::GET, caminho, &[("symbol", nome.clone())]),
        )
        .map_err(|e| erro_consulta(e, simbolo))?;
        let [b] = brutas.as_slice() else {
            return Err(invalida(format!(
                "positionRisk com {} linhas para {nome}, esperada 1",
                brutas.len()
            )));
        };
        let ctx = |m: String| invalida(format!("positionRisk {nome}: {m}"));
        if b.symbol != nome {
            return Err(ctx(format!("linha de {}", b.symbol)));
        }
        posicao_unica(b.position_side.as_deref()).map_err(ctx)?;
        let qtd = decimal_com_sinal(&b.position_amt, "positionAmt").map_err(ctx)?;
        let entrada = decimal(&b.entry_price, "entryPrice").map_err(ctx)?;
        if !qtd.is_zero() && entrada.is_zero() {
            return Err(ctx(format!("posição {qtd} sem preço de entrada")));
        }
        let alavancagem = b
            .leverage
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| ctx(format!("leverage {:?}", b.leverage)))?;
        let margem_isolada = match b.margin_type.to_ascii_lowercase().as_str() {
            "isolated" => true,
            "cross" | "crossed" => false,
            outro => return Err(ctx(format!("marginType {outro:?}"))),
        };
        Ok(PosicaoLida {
            posicao: PosicaoCorretora {
                simbolo: simbolo.clone(),
                qtd,
                entrada: if qtd.is_zero() {
                    Decimal::ZERO
                } else {
                    entrada
                },
            },
            preparo: PreparoFuturos {
                alavancagem,
                margem_isolada,
            },
        })
    }

    /// Margem isolada e a `alavancagem` pedida; devolve o que a corretora ficou usando.
    pub(super) fn preparar(
        &self,
        simbolo: &Simbolo,
        alavancagem: u32,
    ) -> Result<PreparoFuturos, ErroConsulta> {
        let nome = nome_binance(simbolo);
        let caminho = "/fapi/v1/positionSide/dual";
        let modo: ModoPosicao = ler_consulta(caminho, self.cli.assinado(Method::GET, caminho, &[]))
            .map_err(ErroConsulta::from)?;
        if modo.dual_side_position {
            return Err(ErroConsulta::Indisponivel(
                "conta no modo de posição dupla (hedge): só o modo de posição única é suportado"
                    .to_owned(),
            ));
        }
        let pedidos = [
            (
                "/fapi/v1/marginType",
                vec![
                    ("symbol", nome.clone()),
                    ("marginType", "ISOLATED".to_owned()),
                ],
            ),
            (
                "/fapi/v1/leverage",
                vec![
                    ("symbol", nome.clone()),
                    ("leverage", alavancagem.to_string()),
                ],
            ),
        ];
        for (caminho, parametros) in &pedidos {
            let r: Result<Value, ErroBinance> = ler_consulta(
                caminho,
                self.cli.assinado(Method::POST, caminho, parametros),
            );
            match r {
                // A recusa fica visível na leitura final, que o motor confere.
                Ok(_) | Err(ErroBinance::Recusada { .. }) => {}
                Err(e) => return Err(erro_consulta(e, simbolo)),
            }
        }
        Ok(self.posicao(simbolo)?.preparo)
    }

    /// Fundings do símbolo desde `desde` (inclusive), em ordem de instante.
    pub(super) fn fundings_do(
        &self,
        simbolo: &Simbolo,
        desde: DateTime<Utc>,
    ) -> Result<Vec<Funding>, ErroConsulta> {
        let caminho = "/fapi/v1/income";
        let nome = nome_binance(simbolo);
        let parametros = [
            ("symbol", nome.clone()),
            ("incomeType", "FUNDING_FEE".to_owned()),
            ("startTime", ms(desde)),
            ("limit", LIMITE_RENDAS.to_string()),
        ];
        let mut brutas: Vec<RendaBruta> = ler_consulta(
            caminho,
            self.cli.assinado(Method::GET, caminho, &parametros),
        )
        .map_err(|e| erro_consulta(e, simbolo))?;
        if brutas.len() >= LIMITE_RENDAS {
            // A ordem da resposta não é conhecida: cortada, o cursor poderia pular pagamentos.
            return Err(invalida(format!(
                "income com {} lançamentos: pode ter vindo cortada",
                brutas.len()
            )));
        }
        brutas.sort_by_key(|b| (b.time, b.tran_id));
        let mut fundings = Vec::with_capacity(brutas.len());
        for b in brutas {
            let ctx = |m: String| invalida(format!("income {}: {m}", b.tran_id));
            if b.symbol != nome || b.income_type != "FUNDING_FEE" {
                return Err(ctx(format!("{} {}", b.symbol, b.income_type)));
            }
            let em = DateTime::from_timestamp_millis(b.time)
                .ok_or_else(|| ctx(format!("time {}", b.time)))?;
            if em < desde {
                continue;
            }
            if b.asset.is_empty() {
                return Err(ctx("sem ativo".to_owned()));
            }
            fundings.push(Funding {
                venue: VENUE_FUTUROS.to_owned(),
                ambiente: self.ambiente(),
                conta: self.conta().to_owned(),
                simbolo: simbolo.clone(),
                id_externo: b.tran_id.to_string(),
                valor: decimal_com_sinal(&b.income, "income").map_err(ctx)?,
                ativo: b.asset,
                em,
            });
        }
        Ok(fundings)
    }
}
