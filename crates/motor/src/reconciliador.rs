//! Reconciliador (SPEC-003 R5, R6, R13): resolve intenções em `EM_ENVIO`, `INCERTA` e
//! `EM_CONCILIACAO` consultando a corretora pelo `client_order_id`. Roda no início e a cada
//! ciclo, e **nunca** chama `criar_ordem` nem `cancelar_ordem`.
//!
//! Regras:
//! - Ordem **achada** (e conferida: client id, símbolo, mercado e lado) é prova: a intenção vai
//!   para o estado que a corretora mostra, e a ordem e os fills são gravados (fill repetido
//!   conta uma vez). `CANCELADA`/`EXPIRADA` vão direto (R15); sem transição direta, o caminho
//!   passa por `INCERTA` e `EM_CONCILIACAO`, sempre validado pelo domínio.
//! - "Não encontrada" e consulta que falha são **inconclusivas**: `EM_ENVIO` vira `INCERTA`;
//!   depois de N consultas inconclusivas espaçadas, `INCERTA` vira `EM_CONCILIACAO`. Enquanto
//!   houver intenção em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO`, o símbolo fica bloqueado
//!   para novas entradas (R16, no emissor). Nenhuma quantidade de consultas negativas leva a
//!   `REJEITADA`: em `INCERTA` só uma rejeição mostrada pela corretora leva; em
//!   `EM_CONCILIACAO` só o comando do operador (`Banco::rejeitar_por_operador`).
//! - Limite de taxa na consulta interrompe o ciclo (as demais intenções ficam para o próximo).
//! - Um estado **final** mostrado pela corretora (`PREENCHIDA`, `CANCELADA`, `EXPIRADA`) só é
//!   gravado quando os fills gravados somam o executado que ela mostra (R7.D2). Antes disso a
//!   intenção fica em `PARCIAL`: fechar sem os fills liberaria a reserva do que foi executado e
//!   perderia a posição, porque intenção final não é mais consultada.
//!
//! [`acompanhar`] segue as intenções `ABERTA` e `PARCIAL` até o desfecho: grava os fills novos
//! e o estado que a corretora mostra. Também nunca cria nem cancela.
//!
//! [`ler_negocios`] lê, a cada ciclo, os negócios dos símbolos dados (o laço passa os que têm
//! posição do robô) desde o cursor e grava os novos, inclusive os manuais (R7b.D1): é a prova
//! de uma venda manual. Lê também as ordens abertas da conta nesses símbolos e separa as que
//! não são do robô (R7b.D2): uma venda manual pendente bloqueia o saldo e faria a venda de stop
//! do robô ser recusada. Só lê e avisa.

use std::time::Duration;

use autotrade_armazenamento::{Banco, IntencaoGravada, ResultadoConsulta};
use autotrade_dominio::{
    Ambiente, DateTime, Decimal, DecisionId, EstadoOrdem, Intencao, Mercado, Simbolo, Utc,
};
use autotrade_exchange::{Cursor, ErroConsulta, Exchange, OrdemAbertaConta, OrdemRemota};

use crate::ErroMotor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParametrosReconciliacao {
    /// Consultas inconclusivas espaçadas até levar `INCERTA` a `EM_CONCILIACAO`.
    pub consultas_inconclusivas: u32,
    /// Distância mínima entre duas consultas inconclusivas para as duas contarem.
    pub intervalo_entre_consultas: Duration,
    /// `EM_ENVIO` mais novo que isto pode ser um envio em andamento: fica para o próximo ciclo.
    pub espera_em_envio: Duration,
}

impl Default for ParametrosReconciliacao {
    fn default() -> Self {
        ParametrosReconciliacao {
            consultas_inconclusivas: 3,
            intervalo_entre_consultas: Duration::from_secs(30),
            espera_em_envio: Duration::from_secs(10),
        }
    }
}

/// O que aconteceu com uma intenção no ciclo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemReconciliacao {
    pub decision_id: DecisionId,
    pub antes: EstadoOrdem,
    pub depois: EstadoOrdem,
    /// Estados gravados neste ciclo, em ordem (vazio = nada mudou).
    pub caminho: Vec<EstadoOrdem>,
    /// `None` quando a intenção não foi consultada neste ciclo (envio recente).
    pub consulta: Option<ResultadoConsulta>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelatorioReconciliacao {
    pub itens: Vec<ItemReconciliacao>,
    pub fills_novos: usize,
    /// Um limite de taxa interrompeu o ciclo.
    pub interrompido: bool,
}

/// Um ciclo de reconciliação das intenções da `venue`.
pub fn reconciliar(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    p: &ParametrosReconciliacao,
    agora: DateTime<Utc>,
) -> Result<RelatorioReconciliacao, ErroMotor> {
    let pendentes = banco.intencoes_nos_estados(&[
        EstadoOrdem::EmEnvio,
        EstadoOrdem::Incerta,
        EstadoOrdem::EmConciliacao,
    ])?;
    let mut rel = RelatorioReconciliacao::default();
    for g in pendentes.into_iter().filter(|g| g.venue == venue) {
        let i = &g.intencao;
        let did = i.decision_id().clone();
        let antes = i.estado();
        if antes == EstadoOrdem::EmEnvio && recente(&g, p.espera_em_envio, agora) {
            rel.itens.push(ItemReconciliacao {
                decision_id: did,
                antes,
                depois: antes,
                caminho: Vec::new(),
                consulta: None,
            });
            continue;
        }
        let mut caminho = Vec::new();
        let consulta = exchange.consultar_ordem_por_client_id(i.simbolo(), i.client_order_id());
        let (resultado, depois) = match consulta {
            Ok(Some(o)) if ordem_desta_intencao(i, &o) => {
                banco.registrar_consulta(
                    &did,
                    ResultadoConsulta::Achada,
                    &format!("{:?}", o.estado),
                    agora,
                )?;
                banco.gravar_ordem(&did, Some(&o.id_externo), o.qtd_executada, agora)?;
                if o.qtd_executada > Decimal::ZERO {
                    rel.fills_novos += sincronizar_fills(banco, exchange, venue, i, agora)?;
                }
                let destino = destino_conferido(banco, venue, i, &o)?;
                let depois = levar_ao_estado(banco, &did, antes, destino, agora, &mut caminho)?;
                (ResultadoConsulta::Achada, depois)
            }
            Ok(Some(_)) => {
                banco.registrar_consulta(
                    &did,
                    ResultadoConsulta::Falhou,
                    "resposta de outra ordem",
                    agora,
                )?;
                let d = inconclusiva(banco, &did, antes, p, agora, &mut caminho)?;
                (ResultadoConsulta::Falhou, d)
            }
            Ok(None) => {
                banco.registrar_consulta(&did, ResultadoConsulta::NaoEncontrada, "", agora)?;
                let d = inconclusiva(banco, &did, antes, p, agora, &mut caminho)?;
                (ResultadoConsulta::NaoEncontrada, d)
            }
            Err(e) => {
                banco.registrar_consulta(&did, ResultadoConsulta::Falhou, &e.to_string(), agora)?;
                let d = inconclusiva(banco, &did, antes, p, agora, &mut caminho)?;
                rel.interrompido = matches!(e, ErroConsulta::LimiteTaxa { .. });
                (ResultadoConsulta::Falhou, d)
            }
        };
        rel.itens.push(ItemReconciliacao {
            decision_id: did,
            antes,
            depois,
            caminho,
            consulta: Some(resultado),
        });
        if rel.interrompido {
            break;
        }
    }
    Ok(rel)
}

/// Um ciclo de acompanhamento das intenções `ABERTA` e `PARCIAL` da `venue` (R7.D2).
///
/// - Ordem achada e conferida: grava a ordem, os fills novos (repetido conta uma vez: chave
///   venue + ambiente + conta + mercado + símbolo + id do negócio) e o estado que a corretora
///   mostra, se o domínio permite e os fills cobrem o executado ([`destino_conferido`]). Num
///   cancelamento parcial, o desfecho `CANCELADA` libera só o que não foi convertido.
/// - Não achada, outra ordem ou consulta que falha: a intenção fica como está (já existe na
///   corretora; "não achada" não prova nada) e a consulta é gravada como evidência.
/// - Estado sem transição a partir do atual (ex.: `ABERTA` → `REJEITADA`): nada muda e a
///   consulta é gravada com o que a corretora mostrou.
/// - Limite de taxa interrompe o ciclo.
pub fn acompanhar(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    agora: DateTime<Utc>,
) -> Result<RelatorioReconciliacao, ErroMotor> {
    let vivas = banco.intencoes_nos_estados(&[EstadoOrdem::Aberta, EstadoOrdem::Parcial])?;
    let mut rel = RelatorioReconciliacao::default();
    for g in vivas.into_iter().filter(|g| g.venue == venue) {
        let i = &g.intencao;
        let did = i.decision_id().clone();
        let antes = i.estado();
        let mut caminho = Vec::new();
        let (resultado, depois) = match exchange
            .consultar_ordem_por_client_id(i.simbolo(), i.client_order_id())
        {
            Ok(Some(o)) if ordem_desta_intencao(i, &o) => {
                banco.gravar_ordem(&did, Some(&o.id_externo), o.qtd_executada, agora)?;
                if o.qtd_executada > Decimal::ZERO {
                    rel.fills_novos += sincronizar_fills(banco, exchange, venue, i, agora)?;
                }
                let destino = destino_conferido(banco, venue, i, &o)?;
                let detalhe = format!("{:?}", o.estado);
                if destino == antes || antes.pode_ir_para(destino) {
                    banco.registrar_consulta(&did, ResultadoConsulta::Achada, &detalhe, agora)?;
                    let d = levar_ao_estado(banco, &did, antes, destino, agora, &mut caminho)?;
                    (ResultadoConsulta::Achada, d)
                } else {
                    banco.registrar_consulta(
                        &did,
                        ResultadoConsulta::Falhou,
                        &format!("corretora mostra {detalhe}, sem transição a partir de {antes}"),
                        agora,
                    )?;
                    (ResultadoConsulta::Falhou, antes)
                }
            }
            Ok(Some(_)) => {
                banco.registrar_consulta(
                    &did,
                    ResultadoConsulta::Falhou,
                    "resposta de outra ordem",
                    agora,
                )?;
                (ResultadoConsulta::Falhou, antes)
            }
            Ok(None) => {
                banco.registrar_consulta(&did, ResultadoConsulta::NaoEncontrada, "", agora)?;
                (ResultadoConsulta::NaoEncontrada, antes)
            }
            Err(e) => {
                banco.registrar_consulta(&did, ResultadoConsulta::Falhou, &e.to_string(), agora)?;
                rel.interrompido = matches!(e, ErroConsulta::LimiteTaxa { .. });
                (ResultadoConsulta::Falhou, antes)
            }
        };
        rel.itens.push(ItemReconciliacao {
            decision_id: did,
            antes,
            depois,
            caminho,
            consulta: Some(resultado),
        });
        if rel.interrompido {
            break;
        }
    }
    Ok(rel)
}

/// O estado a gravar a partir do que a corretora mostra. Estado final com execução só vale com
/// os fills gravados somando o executado; até lá, `PARCIAL` (a próxima volta tenta de novo).
fn destino_conferido(
    banco: &Banco,
    venue: &str,
    i: &Intencao,
    o: &OrdemRemota,
) -> Result<EstadoOrdem, ErroMotor> {
    let destino = o.estado.estado_local();
    let final_com_execucao = matches!(
        destino,
        EstadoOrdem::Preenchida | EstadoOrdem::Cancelada | EstadoOrdem::Expirada
    ) && o.qtd_executada > Decimal::ZERO;
    if !final_com_execucao {
        return Ok(destino);
    }
    let gravado: Decimal = banco
        .fills_da_ordem(
            venue,
            i.ambiente(),
            i.conta(),
            i.mercado(),
            i.client_order_id(),
        )?
        .iter()
        .map(|f| f.qtd)
        .sum();
    Ok(if gravado < o.qtd_executada {
        EstadoOrdem::Parcial
    } else {
        destino
    })
}

fn recente(g: &IntencaoGravada, espera: Duration, agora: DateTime<Utc>) -> bool {
    match (agora - g.atualizada_em).to_std() {
        Ok(idade) => idade < espera,
        // Relógio voltou: trata como recente e espera o próximo ciclo.
        Err(_) => true,
    }
}

fn ordem_desta_intencao(i: &Intencao, o: &OrdemRemota) -> bool {
    o.client_order_id == *i.client_order_id()
        && o.simbolo == *i.simbolo()
        && o.mercado == i.mercado()
        && o.lado == i.lado()
}

/// Consulta sem prova: `EM_ENVIO` → `INCERTA`; `INCERTA` → `EM_CONCILIACAO` depois de N
/// consultas inconclusivas espaçadas; `EM_CONCILIACAO` fica onde está.
fn inconclusiva(
    banco: &mut Banco,
    did: &DecisionId,
    antes: EstadoOrdem,
    p: &ParametrosReconciliacao,
    agora: DateTime<Utc>,
    caminho: &mut Vec<EstadoOrdem>,
) -> Result<EstadoOrdem, ErroMotor> {
    let mut atual = antes;
    if atual == EstadoOrdem::EmEnvio {
        banco.transicionar(did, EstadoOrdem::Incerta, agora)?;
        atual = EstadoOrdem::Incerta;
        caminho.push(atual);
    }
    if atual == EstadoOrdem::Incerta
        && inconclusivas_espacadas(banco, did, p.intervalo_entre_consultas)?
            >= p.consultas_inconclusivas
    {
        banco.transicionar(did, EstadoOrdem::EmConciliacao, agora)?;
        atual = EstadoOrdem::EmConciliacao;
        caminho.push(atual);
    }
    Ok(atual)
}

/// Conta as consultas não achadas separadas por pelo menos `intervalo` da anterior contada.
fn inconclusivas_espacadas(
    banco: &Banco,
    did: &DecisionId,
    intervalo: Duration,
) -> Result<u32, ErroMotor> {
    let mut n = 0;
    let mut ultima: Option<DateTime<Utc>> = None;
    for c in banco.consultas(did)? {
        if c.resultado == ResultadoConsulta::Achada {
            continue;
        }
        let espacada = match ultima {
            None => true,
            Some(u) => (c.em - u).to_std().is_ok_and(|d| d >= intervalo),
        };
        if espacada {
            n += 1;
            ultima = Some(c.em);
        }
    }
    Ok(n)
}

/// Leva a intenção ao estado que a corretora mostra, direto quando o domínio permite (R13,
/// R15). Sem transição direta, passa por `INCERTA` e `EM_CONCILIACAO`. `EM_CONCILIACAO → REJEITADA` não é feito aqui: fica
/// para o operador.
fn levar_ao_estado(
    banco: &mut Banco,
    did: &DecisionId,
    antes: EstadoOrdem,
    destino: EstadoOrdem,
    agora: DateTime<Utc>,
    caminho: &mut Vec<EstadoOrdem>,
) -> Result<EstadoOrdem, ErroMotor> {
    let mut atual = antes;
    for _ in 0..3 {
        if atual == destino {
            return Ok(atual);
        }
        if atual == EstadoOrdem::EmConciliacao && destino == EstadoOrdem::Rejeitada {
            return Ok(atual);
        }
        let passo = if atual.pode_ir_para(destino) {
            destino
        } else {
            match atual {
                EstadoOrdem::EmEnvio => EstadoOrdem::Incerta,
                EstadoOrdem::Incerta => EstadoOrdem::EmConciliacao,
                _ => {
                    return Err(ErroMotor::RespostaInconsistente(format!(
                        "{}: corretora mostra {destino}, sem caminho a partir de {atual}",
                        did.como_str()
                    )));
                }
            }
        };
        banco.transicionar(did, passo, agora)?;
        atual = passo;
        caminho.push(atual);
    }
    Ok(atual)
}

/// Lê os negócios do símbolo desde o cursor e grava os da conta da intenção (idempotente).
/// Falha na leitura fica para o próximo ciclo: a ordem e o estado já foram gravados.
fn sincronizar_fills(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    i: &Intencao,
    agora: DateTime<Utc>,
) -> Result<usize, ErroMotor> {
    let conta = ContaNegocios {
        venue,
        ambiente: i.ambiente(),
        conta: i.conta(),
        mercado: i.mercado(),
    };
    Ok(ler_simbolo(banco, exchange, &conta, i.simbolo(), agora)?.unwrap_or(0))
}

/// De quem são os negócios lidos.
struct ContaNegocios<'a> {
    venue: &'a str,
    ambiente: Ambiente,
    conta: &'a str,
    mercado: Mercado,
}

/// Negócios novos gravados, ou `Err` com a falha da corretora (nada gravado).
fn ler_simbolo(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    c: &ContaNegocios<'_>,
    simbolo: &Simbolo,
    agora: DateTime<Utc>,
) -> Result<Result<usize, ErroConsulta>, ErroMotor> {
    let chave = format!(
        "negocios|{}|{:?}|{}|{}|{}",
        c.venue, c.ambiente, c.conta, c.mercado, simbolo
    );
    let cursor = match banco.cursor(&chave)? {
        Some(id) => Cursor::AposNegocio(id),
        None => Cursor::Inicio,
    };
    let fills = match exchange.negocios(simbolo, &cursor) {
        Ok(f) => f,
        Err(ErroConsulta::CursorInvalido(_)) => match exchange.negocios(simbolo, &Cursor::Inicio) {
            Ok(f) => f,
            Err(e) => return Ok(Err(e)),
        },
        Err(e) => return Ok(Err(e)),
    };
    let mut novos = 0;
    for f in &fills {
        let desta_conta = f.venue == c.venue
            && f.ambiente == c.ambiente
            && f.conta == c.conta
            && f.mercado == c.mercado;
        if desta_conta && banco.registrar_fill(f)? {
            novos += 1;
        }
    }
    if let Some(ultimo) = fills.last() {
        banco.gravar_cursor(&chave, &ultimo.id_negocio, agora)?;
    }
    Ok(Ok(novos))
}

/// O que a leitura contínua dos negócios fez num ciclo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RelatorioLeitura {
    pub fills_novos: usize,
    /// Ordens vivas na conta que não são de intenção do robô (R7b.D2): alerta para o operador.
    pub ordens_manuais: Vec<OrdemAbertaConta>,
    /// Símbolos cuja leitura falhou (ficam para o próximo ciclo).
    pub falhas: Vec<(Simbolo, String)>,
    /// Um limite de taxa interrompeu a leitura.
    pub interrompido: bool,
}

/// Leitura contínua (R7b.D1): os negócios de cada símbolo desde o cursor, gravados como fills
/// da conta, inclusive os de ordens manuais. Não muda estado de intenção nem cria ordem. Um
/// negócio repetido com outros valores fica como alerta (`Banco::divergencias_fill_desde`).
#[allow(clippy::too_many_arguments)]
pub fn ler_negocios(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    ambiente: Ambiente,
    conta: &str,
    mercado: Mercado,
    simbolos: &[Simbolo],
    agora: DateTime<Utc>,
) -> Result<RelatorioLeitura, ErroMotor> {
    let c = ContaNegocios {
        venue,
        ambiente,
        conta,
        mercado,
    };
    let mut rel = RelatorioLeitura::default();
    for s in simbolos {
        match ler_simbolo(banco, exchange, &c, s, agora)? {
            Ok(n) => rel.fills_novos += n,
            Err(e) => {
                if rel.falhou(s, "negócios", e) {
                    break;
                }
            }
        }
        match exchange.ordens_abertas_da_conta(s) {
            Ok(v) => {
                for o in v {
                    if !e_do_robo(banco, &c, &o)? {
                        rel.ordens_manuais.push(o);
                    }
                }
            }
            Err(e) => {
                if rel.falhou(s, "ordens abertas", e) {
                    break;
                }
            }
        }
    }
    Ok(rel)
}

impl RelatorioLeitura {
    /// Anota a falha; `true` se ela interrompe a leitura (limite de taxa).
    fn falhou(&mut self, s: &Simbolo, o_que: &str, e: ErroConsulta) -> bool {
        let limite = matches!(e, ErroConsulta::LimiteTaxa { .. });
        self.falhas.push((s.clone(), format!("{o_que}: {e}")));
        self.interrompido |= limite;
        limite
    }
}

/// A ordem aberta é de uma intenção do robô nesta conta?
fn e_do_robo(
    banco: &Banco,
    c: &ContaNegocios<'_>,
    o: &OrdemAbertaConta,
) -> Result<bool, ErroMotor> {
    let Ok(cid) = autotrade_dominio::ClientOrderId::novo(o.client_order_id.as_str()) else {
        return Ok(false);
    };
    Ok(banco
        .intencao_por_client_id(c.venue, c.ambiente, c.conta, c.mercado, &cid)?
        .is_some())
}

#[cfg(test)]
mod testes;
