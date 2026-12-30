//! Emissor: transforma uma decisão em, no máximo, um envio à corretora (SPEC-003 R1–R5).
//!
//! 1. `decision_id` determinístico a partir da decisão; `client_order_id` derivado dele.
//! 2. Entrada num símbolo bloqueado (intenção em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO`,
//!    R13 e R16) não é gravada nem
//!    enviada (`Bloqueada`); saídas e stops seguem. Intenção (e reserva) gravadas em `PREPARADA`. Se a decisão já existe, nada é enviado de
//!    novo; só uma intenção ainda em `PREPARADA` (queda antes de `EM_ENVIO`, sem rede) segue.
//! 3. `EM_ENVIO` e a tentativa gravados na mesma transação, **antes** da rede.
//! 4. Uma chamada a `criar_ordem`. Resposta → estado da corretora; recusa → `REJEITADA`;
//!    resultado desconhecido → `INCERTA` (vai para a reconciliação); limite de taxa → nada foi
//!    enviado, `REJEITADA`. Nenhum caminho chama `criar_ordem` de novo.
//!
//! Se o processo cair entre o envio e a gravação da resposta, a intenção fica em `EM_ENVIO` e
//! o reconciliador (R4.D4) a resolve consultando por `client_order_id`.
//!
//! O cancelamento ([`cancelar`], R8.D3) segue a mesma regra: a tentativa é gravada antes da
//! rede, uma por intenção, e nunca se repete; o desfecho incerto fica para o acompanhamento.

use autotrade_armazenamento::{
    Banco, ErroArmazenamento, ExposicaoReservada, NovaReserva, Protecao, ResultadoEnvio,
};
use autotrade_dominio::{
    Ambiente, ClientOrderId, DateTime, Decimal, DecisionId, EstadoOrdem, Intencao, LadoOrdem,
    Mercado, NovaIntencao, Simbolo, TipoOrdem, Utc,
};
use autotrade_exchange::{ErroEnvio, Exchange, PedidoOrdem, RespostaOrdem};
use sha2::{Digest, Sha256};

use crate::ErroMotor;

/// Versão da derivação. Mudar a fórmula exige nova versão: decisões já gravadas continuam com
/// os ids antigos, e um id recalculado diferente após reinício não pode gerar novo envio.
const VERSAO_DERIVACAO: &str = "v1";
/// Prefixo do `client_order_id` (identifica ordens do robô e a versão da derivação).
const PREFIXO_CLIENT_ID: &str = "lat1-";
/// Limite do `newClientOrderId` (doc oficial da Binance de futuros USDⓈ-M, conferida em
/// 29/12/2026: `^[\.A-Z\:/a-z0-9_-]{1,36}$`).
const TAMANHO_CLIENT_ID: usize = 36;

/// Para que serve a ordem. Faz parte da chave: no mesmo candle e lado podem existir saída de
/// uma posição e entrada da oposta, ou entrada e stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Finalidade {
    Entrada,
    Saida,
    Stop,
    /// STOP_MARKET `reduceOnly` deixado na corretora por uma entrada de futuros (R8.D2).
    StopCorretora,
}

impl Finalidade {
    fn texto(self) -> &'static str {
        match self {
            Finalidade::Entrada => "entrada",
            Finalidade::Saida => "saida",
            Finalidade::Stop => "stop",
            Finalidade::StopCorretora => "stop_corretora",
        }
    }
}

/// O que identifica uma decisão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decisao {
    pub ambiente: Ambiente,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    /// Abertura do candle fechado que gerou a decisão.
    pub candle_em: DateTime<Utc>,
    pub lado: LadoOrdem,
    pub finalidade: Finalidade,
}

fn instante_ms(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Instante em UTC com milissegundos, o mesmo texto do `decision_id`.
pub(crate) fn instante_texto(t: DateTime<Utc>) -> String {
    instante_ms(t)
}

/// `decision_id` = `v1|ambiente|conta|mercado|BASE/COTACAO|candle (UTC, ms)|lado|finalidade`.
pub fn decision_id(d: &Decisao) -> Result<DecisionId, ErroMotor> {
    let conta_ok = !d.conta.is_empty()
        && d.conta
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    if !conta_ok {
        return Err(ErroMotor::DecisaoInvalida(format!(
            "conta deve ter só letras, dígitos, '_', '-' ou '.': {:?}",
            d.conta
        )));
    }
    let ambiente = match d.ambiente {
        Ambiente::Demo => "demo",
        Ambiente::Producao => "producao",
    };
    let lado = match d.lado {
        LadoOrdem::Compra => "compra",
        LadoOrdem::Venda => "venda",
    };
    let s = format!(
        "{VERSAO_DERIVACAO}|{ambiente}|{}|{}|{}|{}|{lado}|{}",
        d.conta,
        d.mercado,
        d.simbolo,
        instante_ms(d.candle_em),
        d.finalidade.texto()
    );
    DecisionId::novo(s).map_err(|e| ErroMotor::DecisaoInvalida(e.to_string()))
}

/// `client_order_id` = `lat1-` + os primeiros 31 dígitos hexadecimais do SHA-256 do
/// `decision_id` (36 caracteres, só `[a-z0-9-]`).
pub fn client_order_id(d: &DecisionId) -> Result<ClientOrderId, ErroMotor> {
    let hash = Sha256::digest(d.como_str().as_bytes());
    let mut s = String::with_capacity(TAMANHO_CLIENT_ID);
    s.push_str(PREFIXO_CLIENT_ID);
    for b in hash.iter() {
        s.push_str(&format!("{b:02x}"));
    }
    s.truncate(TAMANHO_CLIENT_ID);
    Ok(ClientOrderId::novo(s)?)
}

/// A decisão do stop na corretora de uma entrada de futuros (R8.D2): a mesma decisão (conta,
/// símbolo, candle), no lado que fecha a posição e com a finalidade `stop_corretora`. O
/// `decision_id` e o client id saem dela como de qualquer decisão, então a mesma entrada dá
/// sempre o mesmo stop: depois de uma queda, o robô acha o stop já gravado em vez de criar outro.
/// Só para entradas de futuros.
pub fn decisao_stop_corretora(entrada: &Decisao) -> Result<Decisao, ErroMotor> {
    if entrada.finalidade != Finalidade::Entrada || entrada.mercado != Mercado::Futuros {
        return Err(ErroMotor::DecisaoInvalida(
            "stop na corretora só de entrada de futuros".to_owned(),
        ));
    }
    Ok(Decisao {
        lado: match entrada.lado {
            LadoOrdem::Compra => LadoOrdem::Venda,
            LadoOrdem::Venda => LadoOrdem::Compra,
        },
        finalidade: Finalidade::StopCorretora,
        ..entrada.clone()
    })
}

/// A decisão de um `decision_id` derivado por [`decision_id`] (o inverso dela). Serve para
/// derivar o stop de uma entrada já gravada, que guarda o id e não a decisão.
pub fn decisao_de(d: &DecisionId) -> Result<Decisao, ErroMotor> {
    let invalido = || ErroMotor::DecisaoInvalida(format!("decision_id {:?}", d.como_str()));
    let partes: Vec<&str> = d.como_str().split('|').collect();
    let [
        versao,
        ambiente,
        conta,
        mercado,
        simbolo,
        candle,
        lado,
        finalidade,
    ] = partes[..]
    else {
        return Err(invalido());
    };
    if versao != VERSAO_DERIVACAO {
        return Err(invalido());
    }
    let decisao = Decisao {
        ambiente: match ambiente {
            "demo" => Ambiente::Demo,
            "producao" => Ambiente::Producao,
            _ => return Err(invalido()),
        },
        conta: conta.to_owned(),
        mercado: match mercado {
            "spot" => Mercado::Spot,
            "futuros" => Mercado::Futuros,
            _ => return Err(invalido()),
        },
        simbolo: simbolo.parse().map_err(|_| invalido())?,
        candle_em: DateTime::parse_from_rfc3339(candle)
            .map_err(|_| invalido())?
            .with_timezone(&Utc),
        lado: match lado {
            "compra" => LadoOrdem::Compra,
            "venda" => LadoOrdem::Venda,
            _ => return Err(invalido()),
        },
        finalidade: match finalidade {
            "entrada" => Finalidade::Entrada,
            "saida" => Finalidade::Saida,
            "stop" => Finalidade::Stop,
            "stop_corretora" => Finalidade::StopCorretora,
            _ => return Err(invalido()),
        },
    };
    // Só o que a derivação produziria de volta (instante com ms, símbolo no formato canônico).
    if decision_id(&decisao)? != *d {
        return Err(invalido());
    }
    Ok(decisao)
}

/// Tudo o que o emissor precisa para uma ordem.
#[derive(Debug, Clone)]
pub struct PedidoEmissao {
    pub decisao: Decisao,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub reduzir_apenas: bool,
    pub versao_politica: String,
    pub reserva: Option<NovaReserva>,
}

/// O que aconteceu com a emissão.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultadoEmissao {
    /// A corretora respondeu com a ordem; `estado` é o estado local gravado.
    Aceita {
        decision_id: DecisionId,
        estado: EstadoOrdem,
        fills_novos: usize,
    },
    /// Recusa definitiva → `REJEITADA`.
    Rejeitada {
        decision_id: DecisionId,
        codigo: i64,
        motivo: String,
    },
    /// Sem saber se a ordem existe → `INCERTA`; o reconciliador decide.
    Incerta {
        decision_id: DecisionId,
        motivo: String,
    },
    /// Limite de taxa: nada foi enviado; a decisão morre em `REJEITADA` e não é reenviada.
    NaoEnviada {
        decision_id: DecisionId,
        tentar_apos: std::time::Duration,
    },
    /// Entrada num símbolo com intenção em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO` (R13, R16):
    /// nada gravado nem enviado.
    Bloqueada { decision_id: DecisionId },
    /// A política de risco recusou a entrada dentro da transação da gravação
    /// ([`emitir_entrada`]): nada gravado nem enviado.
    Recusada {
        decision_id: DecisionId,
        motivo: String,
    },
    /// A decisão já tinha sido enviada (ou está sendo): nenhuma chamada à corretora.
    JaExistia {
        decision_id: DecisionId,
        estado: EstadoOrdem,
    },
}

/// A resposta fala da ordem e da conta desta intenção? Se não, nada é gravado a partir dela
/// e a intenção fica em `EM_ENVIO` para o reconciliador.
fn conferir_resposta(i: &Intencao, r: &RespostaOrdem) -> Result<(), ErroMotor> {
    let o = &r.ordem;
    if o.client_order_id != *i.client_order_id() || o.simbolo != *i.simbolo() {
        return Err(ErroMotor::RespostaInconsistente(format!(
            "resposta da ordem {} em {} para a intenção {}",
            o.client_order_id.como_str(),
            o.simbolo,
            i.decision_id().como_str()
        )));
    }
    for f in &r.fills {
        if f.ambiente != i.ambiente()
            || f.conta != i.conta()
            || f.mercado != i.mercado()
            || f.simbolo != *i.simbolo()
            || f.client_order_id != *i.client_order_id()
        {
            return Err(ErroMotor::RespostaInconsistente(format!(
                "fill {} não é desta intenção ({})",
                f.id_negocio,
                i.decision_id().como_str()
            )));
        }
    }
    Ok(())
}

fn ja_existia(banco: &Banco, did: &DecisionId) -> Result<ResultadoEmissao, ErroMotor> {
    let estado = banco
        .intencao(did)?
        .map(|g| g.intencao.estado())
        .ok_or_else(|| ErroArmazenamento::NaoEncontrada(did.como_str().to_owned()))?;
    Ok(ResultadoEmissao::JaExistia {
        decision_id: did.clone(),
        estado,
    })
}

/// Emite a decisão: no máximo uma chamada a `criar_ordem` por `decision_id`, em qualquer
/// número de chamadas, processos ou reinícios.
pub fn emitir(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    pedido: &PedidoEmissao,
    agora: DateTime<Utc>,
) -> Result<ResultadoEmissao, ErroMotor> {
    match preparar(banco, venue, pedido, agora)? {
        Preparo::Pronta(i) => enviar(banco, exchange, &i, agora),
        Preparo::JaExistia(r) => Ok(r),
    }
}

/// Como [`emitir`], para a **entrada** do laço ao vivo (R7.D1): grava a intenção com reserva,
/// stop e alvo, e decide o risco **dentro da mesma transação** (`decidir` recebe o que já está
/// reservado, com a trava de escrita tomada). Recusa → [`ResultadoEmissao::Recusada`], nada
/// gravado. A finalidade da decisão tem de ser `Entrada` e a reserva é obrigatória.
pub fn emitir_entrada<E: std::fmt::Display>(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    pedido: &PedidoEmissao,
    protecao: &Protecao,
    decidir: impl FnOnce(&ExposicaoReservada) -> Result<(), E>,
    agora: DateTime<Utc>,
) -> Result<ResultadoEmissao, ErroMotor> {
    if pedido.decisao.finalidade != Finalidade::Entrada {
        return Err(ErroMotor::DecisaoInvalida(
            "emitir_entrada só para finalidade Entrada".into(),
        ));
    }
    let reserva = pedido
        .reserva
        .as_ref()
        .ok_or_else(|| ErroMotor::DecisaoInvalida("entrada sem reserva".into()))?;
    let gravar = |b: &mut Banco, i: &Intencao| {
        b.inserir_entrada_protegida(venue, i, reserva, protecao, |e| {
            decidir(e).map_err(|r| r.to_string())
        })
    };
    match preparar_com(banco, venue, pedido, agora, gravar)? {
        Preparo::Pronta(i) => enviar(banco, exchange, &i, agora),
        Preparo::JaExistia(r) => Ok(r),
    }
}

/// Como [`emitir`], para o **stop na corretora** de uma entrada de futuros (R8.D3): grava a
/// intenção com o vínculo à entrada (`Banco::inserir_stop_da_entrada`, que confere lado,
/// disparo, `reduceOnly` e quantidade) e envia uma vez. Recusa do armazenamento →
/// [`ResultadoEmissao::Recusada`], nada gravado. Um stop já gravado em `PREPARADA` (queda antes
/// do envio) é retomado; em qualquer outro estado, `JaExistia`.
pub fn emitir_stop_corretora(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    entrada: &DecisionId,
    pedido: &PedidoEmissao,
    agora: DateTime<Utc>,
) -> Result<ResultadoEmissao, ErroMotor> {
    if pedido.decisao.finalidade != Finalidade::StopCorretora {
        return Err(ErroMotor::DecisaoInvalida(
            "emitir_stop_corretora só para finalidade StopCorretora".into(),
        ));
    }
    let gravar = |b: &mut Banco, i: &Intencao| match b.inserir_stop_da_entrada(venue, entrada, i) {
        Ok(()) => Ok(Ok(())),
        Err(ErroArmazenamento::StopRecusado(m)) => {
            // O mesmo stop já gravado: retomada (ou nada a fazer), não recusa.
            match b.intencao(i.decision_id())? {
                Some(_) => Err(ErroArmazenamento::Duplicada(m)),
                None => Ok(Err(m)),
            }
        }
        Err(e) => Err(e),
    };
    match preparar_com(banco, venue, pedido, agora, gravar)? {
        Preparo::Pronta(i) => enviar(banco, exchange, &i, agora),
        Preparo::JaExistia(r) => Ok(r),
    }
}

/// O que aconteceu com o cancelamento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultadoCancelamento {
    /// A corretora cancelou; a intenção foi para o estado que ela devolveu.
    Cancelada { estado: EstadoOrdem },
    /// Recusa da corretora (ex.: a ordem já executou): o acompanhamento vê o desfecho.
    Rejeitada { codigo: i64, motivo: String },
    /// Sem saber se cancelou: o acompanhamento vê o desfecho.
    Incerta { motivo: String },
    /// Limite de taxa: nada foi enviado, e o robô não tenta de novo.
    NaoEnviada { tentar_apos: std::time::Duration },
    /// Já houve uma tentativa: nenhuma chamada à corretora.
    JaTentado,
}

/// Cancela a ordem da intenção pelo `client_order_id` dela (nunca outra ordem do símbolo, nunca
/// "todas as abertas"). Grava a tentativa antes da rede, uma por intenção, e faz no máximo uma
/// chamada a `cancelar_ordem` em qualquer número de chamadas, processos ou reinícios.
pub fn cancelar(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    venue: &str,
    did: &DecisionId,
    agora: DateTime<Utc>,
) -> Result<ResultadoCancelamento, ErroMotor> {
    let g = banco
        .intencao(did)?
        .ok_or_else(|| ErroArmazenamento::NaoEncontrada(did.como_str().to_owned()))?;
    if g.venue != venue {
        return Err(ErroMotor::DecisaoInvalida(format!(
            "{} é da venue {}, não de {venue}",
            did.como_str(),
            g.venue
        )));
    }
    match banco.iniciar_cancelamento(did, agora) {
        Ok(()) => {}
        Err(ErroArmazenamento::Duplicada(_)) => return Ok(ResultadoCancelamento::JaTentado),
        Err(e) => return Err(e.into()),
    }
    let i = &g.intencao;
    match exchange.cancelar_ordem(i.simbolo(), i.client_order_id()) {
        Ok(r) => {
            if r.ordem.client_order_id != *i.client_order_id() || r.ordem.simbolo != *i.simbolo() {
                banco.concluir_cancelamento(
                    did,
                    ResultadoEnvio::Desconhecido,
                    "resposta de outra ordem",
                    agora,
                )?;
                return Ok(ResultadoCancelamento::Incerta {
                    motivo: "resposta de outra ordem".into(),
                });
            }
            banco.concluir_cancelamento(did, ResultadoEnvio::Aceita, "", agora)?;
            let destino = r.ordem.estado.estado_local();
            let atual = banco
                .intencao(did)?
                .map(|g| g.intencao.estado())
                .unwrap_or(destino);
            if atual != destino && atual.pode_ir_para(destino) {
                banco.transicionar(did, destino, agora)?;
            }
            Ok(ResultadoCancelamento::Cancelada { estado: destino })
        }
        Err(ErroEnvio::Rejeitada { codigo, motivo }) => {
            banco.concluir_cancelamento(did, ResultadoEnvio::Rejeitada, &motivo, agora)?;
            Ok(ResultadoCancelamento::Rejeitada { codigo, motivo })
        }
        Err(ErroEnvio::ResultadoDesconhecido(motivo)) => {
            banco.concluir_cancelamento(did, ResultadoEnvio::Desconhecido, &motivo, agora)?;
            Ok(ResultadoCancelamento::Incerta { motivo })
        }
        Err(ErroEnvio::LimiteTaxa { tentar_apos }) => {
            banco.concluir_cancelamento(
                did,
                ResultadoEnvio::LimiteTaxa,
                &format!("tentar após {tentar_apos:?}"),
                agora,
            )?;
            Ok(ResultadoCancelamento::NaoEnviada { tentar_apos })
        }
    }
}

/// Resultado da etapa de gravação.
enum Preparo {
    /// Intenção em `PREPARADA`, pronta para `enviar`.
    Pronta(Intencao),
    JaExistia(ResultadoEmissao),
}

/// Etapa 1–2: deriva os ids e grava a intenção. Separada de [`enviar`] para os testes
/// reproduzirem, em ordem fixa, dois emissores que leem a mesma intenção em `PREPARADA`.
fn preparar(
    banco: &mut Banco,
    venue: &str,
    pedido: &PedidoEmissao,
    agora: DateTime<Utc>,
) -> Result<Preparo, ErroMotor> {
    let entrada = pedido.decisao.finalidade == Finalidade::Entrada;
    let reserva = pedido.reserva.as_ref();
    preparar_com(banco, venue, pedido, agora, |b, i| {
        if entrada {
            b.inserir_entrada(venue, i, reserva).map(Ok)
        } else {
            b.inserir_intencao(venue, i, reserva).map(Ok)
        }
    })
}

/// [`preparar`] com a gravação escolhida por quem chama. `gravar` devolve `Ok(Err(motivo))`
/// quando a política recusou (nada gravado).
fn preparar_com(
    banco: &mut Banco,
    venue: &str,
    pedido: &PedidoEmissao,
    agora: DateTime<Utc>,
    gravar: impl FnOnce(&mut Banco, &Intencao) -> Result<Result<(), String>, ErroArmazenamento>,
) -> Result<Preparo, ErroMotor> {
    let did = decision_id(&pedido.decisao)?;
    let nova = Intencao::nova(NovaIntencao {
        decision_id: did.clone(),
        client_order_id: client_order_id(&did)?,
        ambiente: pedido.decisao.ambiente,
        conta: pedido.decisao.conta.clone(),
        mercado: pedido.decisao.mercado,
        simbolo: pedido.decisao.simbolo.clone(),
        lado: pedido.decisao.lado,
        tipo: pedido.tipo,
        qtd: pedido.qtd,
        reduzir_apenas: pedido.reduzir_apenas,
        versao_politica: pedido.versao_politica.clone(),
        criada_em: agora,
    })?;

    // 2. Grava a intenção. Se já existe, vale a gravada (a primeira decisão).
    // Entrada: a checagem do bloqueio (R16) e a gravação são uma transação só.
    match gravar(banco, &nova) {
        Ok(Ok(())) => Ok(Preparo::Pronta(nova)),
        Ok(Err(motivo)) => Ok(Preparo::JaExistia(ResultadoEmissao::Recusada {
            decision_id: did,
            motivo,
        })),
        Err(ErroArmazenamento::SimboloBloqueado(_)) => {
            Ok(Preparo::JaExistia(ResultadoEmissao::Bloqueada {
                decision_id: did,
            }))
        }
        Err(ErroArmazenamento::Duplicada(_)) => match banco.intencao(&did)? {
            // Retomada de uma intenção que caiu antes de EM_ENVIO. Para entradas, chegar aqui
            // já prova que o símbolo estava livre: `inserir_entrada` confere o bloqueio antes
            // de acusar `Duplicada`.
            Some(g) if g.intencao.estado() == EstadoOrdem::Preparada && g.venue == venue => {
                Ok(Preparo::Pronta(g.intencao))
            }
            _ => Ok(Preparo::JaExistia(ja_existia(banco, &did)?)),
        },
        Err(e) => Err(e.into()),
    }
}

/// Etapa 3–4: `EM_ENVIO` antes da rede e uma chamada a `criar_ordem`.
fn enviar(
    banco: &mut Banco,
    exchange: &dyn Exchange,
    intencao: &Intencao,
    agora: DateTime<Utc>,
) -> Result<ResultadoEmissao, ErroMotor> {
    let did = intencao.decision_id().clone();

    // 3. EM_ENVIO antes da rede. Falha aqui = outro emissor já começou: não envia.
    match banco.iniciar_envio(&did, agora) {
        Ok(()) => {}
        Err(ErroArmazenamento::Dominio(_) | ErroArmazenamento::Duplicada(_)) => {
            return ja_existia(banco, &did);
        }
        Err(e) => return Err(e.into()),
    }

    // 4. Uma chamada. Daqui em diante, erro de gravação deixa a intenção em EM_ENVIO para o
    //    reconciliador; nunca volta à corretora.
    let resposta = exchange.criar_ordem(&PedidoOrdem::da_intencao(intencao));
    match resposta {
        Ok(r) => {
            conferir_resposta(intencao, &r)?;
            banco.concluir_envio(&did, ResultadoEnvio::Aceita, "", agora)?;
            banco.gravar_ordem(
                &did,
                Some(&r.ordem.id_externo),
                r.ordem.qtd_executada,
                agora,
            )?;
            let mut fills_novos = 0;
            for f in &r.fills {
                if banco.registrar_fill(f)? {
                    fills_novos += 1;
                }
            }
            let destino = r.ordem.estado.estado_local();
            if EstadoOrdem::EmEnvio.pode_ir_para(destino) {
                banco.transicionar(&did, destino, agora)?;
                Ok(ResultadoEmissao::Aceita {
                    decision_id: did,
                    estado: destino,
                    fills_novos,
                })
            } else {
                // Com a R15, todo estado que a corretora devolve sai de EM_ENVIO direto
                // (EXPIRADA e CANCELADA inclusive). Isto é defesa: um estado sem transição
                // direta fica INCERTA e a reconciliação confirma pela consulta.
                banco.transicionar(&did, EstadoOrdem::Incerta, agora)?;
                Ok(ResultadoEmissao::Incerta {
                    decision_id: did,
                    motivo: format!("resposta com estado {destino}, sem transição direta"),
                })
            }
        }
        Err(ErroEnvio::Rejeitada { codigo, motivo }) => {
            banco.concluir_envio(&did, ResultadoEnvio::Rejeitada, &motivo, agora)?;
            banco.transicionar(&did, EstadoOrdem::Rejeitada, agora)?;
            Ok(ResultadoEmissao::Rejeitada {
                decision_id: did,
                codigo,
                motivo,
            })
        }
        Err(ErroEnvio::ResultadoDesconhecido(motivo)) => {
            banco.concluir_envio(&did, ResultadoEnvio::Desconhecido, &motivo, agora)?;
            banco.transicionar(&did, EstadoOrdem::Incerta, agora)?;
            Ok(ResultadoEmissao::Incerta {
                decision_id: did,
                motivo,
            })
        }
        Err(ErroEnvio::LimiteTaxa { tentar_apos }) => {
            banco.concluir_envio(
                &did,
                ResultadoEnvio::LimiteTaxa,
                &format!("tentar após {tentar_apos:?}"),
                agora,
            )?;
            banco.transicionar(&did, EstadoOrdem::Rejeitada, agora)?;
            Ok(ResultadoEmissao::NaoEnviada {
                decision_id: did,
                tentar_apos,
            })
        }
    }
}

#[cfg(test)]
mod testes;
