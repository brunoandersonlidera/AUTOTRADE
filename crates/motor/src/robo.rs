//! Laço do robô ao vivo (R7.D1), na ordem de `referencia/python/robo/robo.py`, com o que o
//! Python não tinha antes de decidir:
//!
//! 0. **Reconciliação** das intenções em `EM_ENVIO`, `INCERTA` e `EM_CONCILIACAO`,
//!    **acompanhamento** das `ABERTA` e `PARCIAL` (fills novos e desfecho, R7.D2) e **descarte**
//!    das `PREPARADA` mais velhas que o prazo (SPEC-003 R17; libera a reserva). Depois, a
//!    **leitura contínua** dos negócios dos símbolos com posição do robô (R7b.D1): grava também
//!    os de ordens manuais, que não mudam a posição do robô mas provam uma venda manual. Um
//!    negócio repetido com outros valores vira alerta no relatório (vale o gravado). A mesma
//!    leitura traz as ordens abertas à mão nesses símbolos e as vendas manuais ainda não
//!    liberadas (R7b.D2): só avisos; quem decide é o operador.
//! 1. **Stops e alvos** de cada posição aberta, a cada ciclo e antes dos sinais (SPEC-002 R6),
//!    com o último preço. A posição vem dos fills gravados; stop e alvo foram gravados com a
//!    entrada.
//! 2. **Capital** (cotação livre + posições a preço de agora) e **base do dia** gravada no banco
//!    (SPEC-002 P8).
//! 3. **Sinais** só em candle fechado novo: cruzamento de baixa fecha a posição; de alta abre,
//!    se não houver posição. A entrada é quantizada pelas regras do símbolo **antes** de gravar
//!    a intenção, e o risco (perda diária, máximo de posições, orçamento) é decidido **dentro**
//!    da transação que grava intenção, reserva, stop e alvo.
//!
//! O último candle visto por símbolo é gravado **depois** de tratar o candle: se o processo cair
//! no meio, o mesmo candle é tratado de novo e as decisões têm os mesmos ids (nada é enviado
//! duas vezes; uma `PREPARADA` é retomada).
//!
//! Nenhum caminho reenvia uma ordem: uma saída recusada só volta como decisão nova no candle
//! seguinte, se o stop ainda valer.
//!
//! **Futuros (R8.D3)**, no mesmo laço, com o perfil de futuros e estas diferenças:
//! - **preparação** do símbolo antes da primeira entrada: margem isolada e a alavancagem do
//!   perfil. O que a corretora devolveu é gravado; se não bate, o símbolo não recebe entradas
//!   (as saídas seguem) e há alerta. O robô nunca pede mais alavancagem que a do perfil;
//! - entradas **compradas e vendidas** (o cruzamento contrário fecha e, se o filtro permitir,
//!   abre o outro lado, como a referência Python); tamanho com a alavancagem; a reserva é a
//!   margem (`valor ÷ alavancagem`); stop e alvo no passo de preço, arredondados para o lado da
//!   entrada;
//! - **stop na corretora** (STOP_MARKET `reduceOnly`) depois que a entrada chega ao desfecho,
//!   pela posição; recusado ou incerto, alerta e nenhum reenvio;
//! - **vigia local** do stop pelo preço de marcação enquanto o stop da corretora não estiver
//!   aceito; o alvo é sempre local, pela marcação;
//! - **saída** a mercado `reduceOnly`; preenchida, o stop da corretora é cancelado **só pelo id
//!   dele**, uma tentativa. Enquanto um stop do robô estiver vivo no símbolo, nenhuma entrada
//!   nova (um stop velho poderia fechar parte da posição nova). Um stop executado na corretora
//!   fecha a posição pelos fills, sem venda nova;
//! - **funding** lido a cada ciclo nos símbolos com posição; o divergente vira alerta;
//! - capital = saldo da moeda de margem (livre + bloqueado) + PnL não realizado das posições.

use std::collections::{BTreeMap, BTreeSet};

use autotrade_armazenamento::{
    Banco, DivergenciaFill, ExposicaoReservada, NovaReserva, PosicaoAberta, Protecao,
    ResultadoFunding,
};
use autotrade_dominio::config::{ConfigRisco, Timeframe};
use autotrade_dominio::{
    Ambiente, DateTime, Decimal, DecisionId, EstadoOrdem, Funding, Lado, LadoOrdem, Mercado,
    Simbolo, Sinal, TipoOrdem, Utc,
};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::Exchange;
use autotrade_risco::{
    DiaRisco, Efeito, PedidoRisco, PoliticaRisco, SituacaoVenue, avaliar, precos_saida,
    tamanho_posicao,
};

use crate::ErroMotor;
use crate::emissor::{
    Decisao, Finalidade, PedidoEmissao, ResultadoCancelamento, ResultadoEmissao, cancelar,
    decisao_de, decisao_stop_corretora, emitir, emitir_entrada, emitir_stop_corretora,
};
use crate::reconciliador::{
    ParametrosReconciliacao, RelatorioLeitura, RelatorioReconciliacao, acompanhar, ler_negocios,
    reconciliar,
};

/// Tudo o que o laço precisa saber da conta e da estratégia.
#[derive(Debug, Clone)]
pub struct ConfigRobo {
    pub venue: String,
    pub ambiente: Ambiente,
    pub conta: String,
    pub pares: Vec<Simbolo>,
    /// Moeda de todos os pares e do capital (orçamento e base do dia).
    pub moeda_cotacao: String,
    pub timeframe: Timeframe,
    pub estrategia: EmaCross,
    /// Spot ou futuros (R8.D3).
    pub mercado: Mercado,
    /// 1 no spot; a do perfil em futuros. O robô nunca pede mais que isto.
    pub alavancagem: u32,
    /// O risco do perfil do mercado (`[futuros.risco]` em futuros).
    pub risco: ConfigRisco,
    pub politica: PoliticaRisco,
    pub reconciliacao: ParametrosReconciliacao,
    /// `PREPARADA` criada há mais que isto é descartada (R17).
    pub prazo_preparada: chrono::Duration,
}

impl ConfigRobo {
    /// Chave do cursor com o último candle tratado do símbolo.
    pub fn chave_ultimo_candle(&self, s: &Simbolo) -> String {
        format!(
            "ultimo_candle|{}|{:?}|{}|{}|{}",
            self.venue, self.ambiente, self.conta, self.mercado, s
        )
    }

    /// Chave do cursor com a preparação gravada do símbolo de futuros.
    fn chave_preparo(&self, s: &Simbolo) -> String {
        format!(
            "preparo_futuros|{}|{:?}|{}|{}",
            self.venue, self.ambiente, self.conta, s
        )
    }

    /// Chave do cursor com o instante do último funding lido do símbolo.
    fn chave_funding(&self, s: &Simbolo) -> String {
        format!(
            "funding|{}|{:?}|{}|{}",
            self.venue, self.ambiente, self.conta, s
        )
    }

    fn conferir(&self) -> Result<(), ErroMotor> {
        if let Some(p) = self
            .pares
            .iter()
            .find(|p| p.cotacao() != self.moeda_cotacao)
        {
            return Err(ErroMotor::DecisaoInvalida(format!(
                "par {p} fora da moeda de cotação {}",
                self.moeda_cotacao
            )));
        }
        let alavancagem_ok = match self.mercado {
            Mercado::Spot => self.alavancagem == 1,
            Mercado::Futuros => (1..=125).contains(&self.alavancagem),
        };
        if !alavancagem_ok {
            return Err(ErroMotor::DecisaoInvalida(format!(
                "alavancagem {} inválida para {}",
                self.alavancagem, self.mercado
            )));
        }
        if self.prazo_preparada <= chrono::Duration::zero() {
            return Err(ErroMotor::DecisaoInvalida(
                "prazo de PREPARADA deve ser positivo".into(),
            ));
        }
        Ok(())
    }
}

/// Por que uma posição foi fechada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotivoSaida {
    Stop,
    Alvo,
    Cruzamento,
}

/// O que o laço fez (ou deixou de fazer) num símbolo.
#[derive(Debug, Clone, PartialEq)]
pub enum Evento {
    Saida {
        simbolo: Simbolo,
        motivo: MotivoSaida,
        preco: Decimal,
        qtd: Decimal,
        resultado: ResultadoEmissao,
    },
    Entrada {
        simbolo: Simbolo,
        preco: Decimal,
        qtd: Decimal,
        protecao: Protecao,
        resultado: ResultadoEmissao,
    },
    /// Nada enviado; `motivo` diz por quê (dado que faltou, poeira, saída pendente…).
    Ignorado { simbolo: Simbolo, motivo: String },
    /// Stop na corretora de uma posição de futuros (R8.D3).
    StopCorretora {
        simbolo: Simbolo,
        qtd: Decimal,
        disparo: Decimal,
        resultado: ResultadoEmissao,
    },
    /// Cancelamento do stop na corretora depois da saída (R8.D3).
    CancelamentoStop {
        simbolo: Simbolo,
        resultado: ResultadoCancelamento,
    },
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RelatorioCiclo {
    pub reconciliacao: RelatorioReconciliacao,
    /// Ordens `ABERTA` e `PARCIAL` seguidas até o desfecho (R7.D2).
    pub acompanhamento: RelatorioReconciliacao,
    /// `PREPARADA` velhas descartadas (R17).
    pub descartadas: Vec<DecisionId>,
    /// Leitura contínua dos negócios dos símbolos com posição do robô (R7b.D1).
    pub negocios: RelatorioLeitura,
    /// Negócios recebidos de novo com valores diferentes dos gravados neste ciclo: alerta para o
    /// operador; o gravado vale (R7b.D1).
    pub divergencias: Vec<DivergenciaFill>,
    /// Símbolos com posição do robô e venda manual ainda não liberada, com a quantidade livre
    /// (R7b.D2): o operador decide com `autotrade operador liberar`. A cada ciclo, até liberar.
    pub vendas_manuais: Vec<(Simbolo, Decimal)>,
    /// Capital estimado no ciclo; `None` sem saldos (entradas não acontecem).
    pub capital: Option<Decimal>,
    pub eventos: Vec<Evento>,
    /// Futuros (R8.D3): avisos para o operador — preparação que não bateu, posição sem stop
    /// aceito na corretora, cancelamento do stop que não se confirmou. Só avisos; nada é
    /// reenviado.
    pub alertas: Vec<(Simbolo, String)>,
    /// Pagamentos de funding novos gravados no ciclo.
    pub fundings_novos: usize,
    /// Funding recebido com valores diferentes do gravado, `(recebido, gravado)`: vale o
    /// gravado.
    pub fundings_divergentes: Vec<(Funding, Funding)>,
}

/// Estados em que uma saída ainda pode executar: enquanto houver uma, outra não é decidida
/// (venderia duas vezes a mesma posição).
const SAIDA_VIVA: [EstadoOrdem; 6] = [
    EstadoOrdem::Preparada,
    EstadoOrdem::EmEnvio,
    EstadoOrdem::Aberta,
    EstadoOrdem::Parcial,
    EstadoOrdem::Incerta,
    EstadoOrdem::EmConciliacao,
];

/// Estado do stop na corretora que já protege a posição.
fn stop_aceito(e: EstadoOrdem) -> bool {
    matches!(e, EstadoOrdem::Aberta | EstadoOrdem::Parcial)
}

pub struct Robo<'a> {
    cfg: ConfigRobo,
    banco: &'a mut Banco,
    exchange: &'a dyn Exchange,
}

impl<'a> Robo<'a> {
    pub fn novo(
        cfg: ConfigRobo,
        banco: &'a mut Banco,
        exchange: &'a dyn Exchange,
    ) -> Result<Self, ErroMotor> {
        cfg.conferir()?;
        Ok(Robo {
            cfg,
            banco,
            exchange,
        })
    }

    pub fn banco(&mut self) -> &mut Banco {
        self.banco
    }

    fn ignorar(rel: &mut RelatorioCiclo, simbolo: &Simbolo, motivo: impl Into<String>) {
        rel.eventos.push(Evento::Ignorado {
            simbolo: simbolo.clone(),
            motivo: motivo.into(),
        });
    }

    fn decisao(
        &self,
        simbolo: &Simbolo,
        candle_em: DateTime<Utc>,
        lado: LadoOrdem,
        f: Finalidade,
    ) -> Decisao {
        Decisao {
            ambiente: self.cfg.ambiente,
            conta: self.cfg.conta.clone(),
            mercado: self.cfg.mercado,
            simbolo: simbolo.clone(),
            candle_em,
            lado,
            finalidade: f,
        }
    }

    /// Abertura do candle em que `agora` está: o instante das decisões de stop e alvo.
    fn candle_de(&self, agora: DateTime<Utc>) -> DateTime<Utc> {
        let seg = i64::from(self.cfg.timeframe.segundos()).max(1);
        let t = agora.timestamp().div_euclid(seg) * seg;
        DateTime::from_timestamp(t, 0).unwrap_or(agora)
    }

    /// Uma volta do laço.
    pub fn ciclo(&mut self, agora: DateTime<Utc>) -> Result<RelatorioCiclo, ErroMotor> {
        let divergencias_antes = self.banco.total_divergencias_fill()?;
        let mut rel = RelatorioCiclo {
            reconciliacao: reconciliar(
                self.banco,
                self.exchange,
                &self.cfg.venue,
                &self.cfg.reconciliacao,
                agora,
            )?,
            ..RelatorioCiclo::default()
        };
        rel.acompanhamento = acompanhar(self.banco, self.exchange, &self.cfg.venue, agora)?;
        rel.descartadas = self.descartar_velhas(agora)?;

        // Um fill do robô que só chegue por esta leitura muda a posição: ela é lida depois.
        let com_posicao: Vec<Simbolo> = self.posicoes()?.into_keys().collect();
        rel.negocios = ler_negocios(
            self.banco,
            self.exchange,
            &self.cfg.venue,
            self.cfg.ambiente,
            &self.cfg.conta,
            self.cfg.mercado,
            &com_posicao,
            agora,
        )?;

        let futuros = self.cfg.mercado == Mercado::Futuros;
        let mut posicoes = self.posicoes()?;
        if futuros {
            self.ler_fundings(&mut rel, &posicoes)?;
        }
        // Em futuros a lista vem vazia: a liberação de venda manual é do spot (R7b.D2).
        for s in posicoes.keys() {
            let livre: Decimal = self
                .banco
                .vendas_manuais_livres(
                    &self.cfg.venue,
                    self.cfg.ambiente,
                    &self.cfg.conta,
                    Mercado::Spot,
                    s,
                )?
                .iter()
                .map(|v| v.livre)
                .sum();
            if livre > Decimal::ZERO {
                rel.vendas_manuais.push((s.clone(), livre));
            }
        }
        let mut simbolos: BTreeSet<Simbolo> = self.cfg.pares.iter().cloned().collect();
        simbolos.extend(posicoes.keys().cloned());
        // Futuros: tudo pela marcação (stops, alvos, tamanho e PnL não realizado).
        let mut precos = BTreeMap::new();
        for s in &simbolos {
            let preco = if futuros {
                self.exchange.preco_marcacao(s)
            } else {
                self.exchange.preco(s)
            };
            match preco {
                Ok(p) => {
                    precos.insert(s.clone(), p);
                }
                Err(e) => Self::ignorar(&mut rel, s, format!("sem preço: {e}")),
            }
        }

        // 1) stops e alvos, antes dos sinais
        let candle_agora = self.candle_de(agora);
        let mut saida_tentada = BTreeSet::new();
        let abertas: Vec<PosicaoAberta> = posicoes.values().cloned().collect();
        for p in &abertas {
            let Some(&preco) = precos.get(&p.simbolo) else {
                continue;
            };
            let Some(pr) = p.protecao else {
                Self::ignorar(&mut rel, &p.simbolo, "posição sem stop gravado");
                continue;
            };
            // Futuros: com o stop aceito na corretora, quem executa o stop é ela.
            let vigia_stop = !futuros || !self.stop_da_posicao_aceito(p)?;
            let (no_stop, no_alvo) = match p.lado {
                Lado::Comprado => (preco <= pr.stop, pr.alvo.is_some_and(|a| preco >= a)),
                Lado::Vendido => (preco >= pr.stop, pr.alvo.is_some_and(|a| preco <= a)),
            };
            let motivo = if vigia_stop && no_stop {
                MotivoSaida::Stop
            } else if no_alvo {
                MotivoSaida::Alvo
            } else {
                continue;
            };
            let f = match motivo {
                MotivoSaida::Stop => Finalidade::Stop,
                _ => Finalidade::Saida,
            };
            // Uma tentativa de saída por símbolo e ciclo; a posição só deixa de contar
            // (para capital, máximo de posições e nova entrada) com a venda preenchida.
            saida_tentada.insert(p.simbolo.clone());
            if self.sair(&mut rel, p, candle_agora, f, motivo, preco, agora)? {
                posicoes.remove(&p.simbolo);
            }
        }

        // 2) capital e base do dia
        let capital = self.capital(&posicoes, &precos);
        rel.capital = capital;
        let dia = match capital {
            Some(c) => {
                let b = self.banco.base_do_dia(
                    &self.cfg.venue,
                    self.cfg.ambiente,
                    &self.cfg.conta,
                    agora,
                    c.max(Decimal::ZERO),
                )?;
                Some(DiaRisco {
                    dia: b.dia,
                    capital_inicio: b.capital_inicio,
                })
            }
            None => None,
        };

        // 3) sinais em candle fechado novo
        let n_min = self.cfg.estrategia.candles_minimos();
        for s in self.cfg.pares.clone() {
            let candles = match self.exchange.candles(&s, self.cfg.timeframe, n_min) {
                Ok(c) => c,
                Err(e) => {
                    Self::ignorar(&mut rel, &s, format!("sem candles: {e}"));
                    continue;
                }
            };
            if candles.len() < n_min / 2 {
                Self::ignorar(&mut rel, &s, format!("só {} candles", candles.len()));
                continue;
            }
            let Some(ultimo) = candles.last() else {
                continue;
            };
            let candle_em = ultimo.aberto_em();
            let chave = self.cfg.chave_ultimo_candle(&s);
            let visto = crate::emissor::instante_texto(candle_em);
            if self.banco.cursor(&chave)?.as_deref() == Some(visto.as_str()) {
                continue;
            }
            let linhas = self
                .cfg
                .estrategia
                .calcular(&candles)
                .map_err(|e| ErroMotor::DecisaoInvalida(format!("estratégia em {s}: {e}")))?;
            let Some(linha) = linhas.last() else {
                continue;
            };
            let preco = precos.get(&s).copied().unwrap_or(ultimo.fechamento());
            // O cruzamento contrário fecha a posição; sem posição, abre o lado do sinal se o
            // filtro deixar (vendida só em futuros), como a referência Python.
            let (contraria, abrir) = match linha.saida.sinal {
                Sinal::Nada => (None, None),
                Sinal::Venda => (
                    Some(Lado::Comprado),
                    (futuros && linha.saida.permite_short).then_some(Lado::Vendido),
                ),
                Sinal::Compra => (
                    Some(Lado::Vendido),
                    linha.saida.permite_long.then_some(Lado::Comprado),
                ),
            };
            if let Some(contraria) = contraria
                && let Some(p) = posicoes.get(&s).cloned()
                && p.lado == contraria
                && saida_tentada.insert(s.clone())
                && self.sair(
                    &mut rel,
                    &p,
                    candle_em,
                    Finalidade::Saida,
                    MotivoSaida::Cruzamento,
                    preco,
                    agora,
                )?
            {
                posicoes.remove(&s);
            }
            if let Some(lado) = abrir
                && !posicoes.contains_key(&s)
            {
                self.entrar(
                    &mut rel,
                    &s,
                    lado,
                    candle_em,
                    preco,
                    capital,
                    dia.as_ref(),
                    posicoes.len(),
                    agora,
                )?;
            }
            self.banco.gravar_cursor(&chave, &visto, agora)?;
        }
        if futuros {
            self.garantir_stops(&mut rel, agora)?;
        }
        rel.divergencias = self.banco.divergencias_fill_desde(divergencias_antes)?;
        Ok(rel)
    }

    // --- futuros (R8.D3) ------------------------------------------------------------------

    /// Lê o funding dos símbolos com posição, do último lido (ou da abertura da posição) em
    /// diante, e grava. O mesmo pagamento de novo não muda nada; com outro valor, alerta.
    fn ler_fundings(
        &mut self,
        rel: &mut RelatorioCiclo,
        posicoes: &BTreeMap<Simbolo, PosicaoAberta>,
    ) -> Result<(), ErroMotor> {
        for (s, p) in posicoes {
            let chave = self.cfg.chave_funding(s);
            let desde = match self.banco.cursor(&chave)? {
                Some(t) => DateTime::parse_from_rfc3339(&t)
                    .map(|t| t.with_timezone(&Utc))
                    .map_err(|_| ErroMotor::DecisaoInvalida(format!("cursor {chave}: {t:?}")))?,
                None => p.aberta_em,
            };
            let lidos = match self.exchange.fundings(s, desde) {
                Ok(l) => l,
                Err(e) => {
                    Self::ignorar(rel, s, format!("funding não lido: {e}"));
                    continue;
                }
            };
            let mut ultimo = None;
            for f in lidos {
                match self.banco.registrar_funding(&f)? {
                    ResultadoFunding::Novo => rel.fundings_novos += 1,
                    ResultadoFunding::Repetido => {}
                    ResultadoFunding::Divergente { gravado } => {
                        rel.fundings_divergentes.push((f.clone(), gravado));
                    }
                }
                ultimo = ultimo.max(Some(f.em));
            }
            if let Some(t) = ultimo {
                // O instante lido de novo no próximo ciclo só dá `Repetido`.
                self.banco
                    .gravar_cursor(&chave, &crate::emissor::instante_texto(t), t)?;
            }
        }
        Ok(())
    }

    /// Margem isolada e a alavancagem do perfil no símbolo, conferidas com o que a corretora
    /// devolveu e gravadas. Com o gravado igual ao perfil, não pergunta de novo; diferente, o
    /// símbolo não recebe entradas e a preparação é pedida de novo só na próxima entrada.
    fn preparar(
        &mut self,
        rel: &mut RelatorioCiclo,
        s: &Simbolo,
        agora: DateTime<Utc>,
    ) -> Result<bool, ErroMotor> {
        let chave = self.cfg.chave_preparo(s);
        let esperado = format!("isolada|{}", self.cfg.alavancagem);
        if self.banco.cursor(&chave)?.as_deref() == Some(esperado.as_str()) {
            return Ok(true);
        }
        let p = match self.exchange.preparar_futuros(s, self.cfg.alavancagem) {
            Ok(p) => p,
            Err(e) => {
                rel.alertas
                    .push((s.clone(), format!("preparação de futuros falhou: {e}")));
                return Ok(false);
            }
        };
        let margem = if p.margem_isolada {
            "isolada"
        } else {
            "cruzada"
        };
        let devolvido = format!("{margem}|{}", p.alavancagem);
        self.banco.gravar_cursor(&chave, &devolvido, agora)?;
        if devolvido != esperado {
            rel.alertas.push((
                s.clone(),
                format!(
                    "a corretora ficou com margem {margem} e alavancagem {}x; o perfil pede \
                     isolada e {}x: o símbolo não recebe entradas",
                    p.alavancagem, self.cfg.alavancagem
                ),
            ));
            return Ok(false);
        }
        Ok(true)
    }

    /// O stop na corretora da entrada da posição está aceito (`ABERTA` ou `PARCIAL`)?
    fn stop_da_posicao_aceito(&self, p: &PosicaoAberta) -> Result<bool, ErroMotor> {
        Ok(self
            .banco
            .stop_da_entrada(&p.decision_id_entrada)?
            .is_some_and(|g| stop_aceito(g.intencao.estado())))
    }

    /// Algum stop na corretora do robô ainda pode executar no símbolo?
    fn stop_vivo(&self, s: &Simbolo) -> Result<bool, ErroMotor> {
        Ok(self
            .banco
            .intencoes_nos_estados(&SAIDA_VIVA)?
            .iter()
            .any(|g| {
                let i = &g.intencao;
                g.venue == self.cfg.venue
                    && i.ambiente() == self.cfg.ambiente
                    && i.conta() == self.cfg.conta
                    && i.mercado() == self.cfg.mercado
                    && i.simbolo() == s
                    && matches!(i.tipo(), TipoOrdem::StopMercado { .. })
            }))
    }

    /// Cada posição de futuros cuja entrada chegou ao desfecho tem stop na corretora: cria o
    /// que falta (uma vez por entrada) e alerta, a cada ciclo, a posição cujo stop não está
    /// aceito.
    fn garantir_stops(
        &mut self,
        rel: &mut RelatorioCiclo,
        agora: DateTime<Utc>,
    ) -> Result<(), ErroMotor> {
        for p in self.posicoes()?.into_values() {
            let s = p.simbolo.clone();
            let Some(entrada) = self.banco.intencao(&p.decision_id_entrada)? else {
                continue;
            };
            // Com a entrada ainda viva, o stop pela parte executada deixaria o resto sem stop
            // (o segundo stop é recusado): a vigia local cobre até o desfecho.
            if !matches!(
                entrada.intencao.estado(),
                EstadoOrdem::Preenchida | EstadoOrdem::Cancelada | EstadoOrdem::Expirada
            ) {
                continue;
            }
            if let Some(g) = self.banco.stop_da_entrada(&p.decision_id_entrada)? {
                let e = g.intencao.estado();
                if !stop_aceito(e) {
                    rel.alertas.push((
                        s,
                        format!(
                            "posição {:?} de {} sem stop aceito na corretora (stop {e}); a \
                             vigia local continua e nada é reenviado",
                            p.lado, p.qtd
                        ),
                    ));
                }
                continue;
            }
            let Some(pr) = p.protecao else {
                rel.alertas.push((s, "posição sem stop gravado".to_owned()));
                continue;
            };
            let regras = match self.exchange.regras_simbolo(&s) {
                Ok(r) => r,
                Err(e) => {
                    rel.alertas
                        .push((s, format!("posição sem stop na corretora: sem regras: {e}")));
                    continue;
                }
            };
            let qtd = match regras.quantizar_qtd(p.qtd) {
                Ok(q) => q,
                Err(e) => {
                    rel.alertas
                        .push((s, format!("posição sem stop na corretora: {e}")));
                    continue;
                }
            };
            let decisao = decisao_stop_corretora(&decisao_de(&p.decision_id_entrada)?)?;
            let pedido = PedidoEmissao {
                decisao,
                tipo: TipoOrdem::StopMercado { disparo: pr.stop },
                qtd,
                reduzir_apenas: true,
                versao_politica: self.cfg.politica.versao().to_string(),
                reserva: None,
            };
            let resultado = emitir_stop_corretora(
                self.banco,
                self.exchange,
                &self.cfg.venue,
                &p.decision_id_entrada,
                &pedido,
                agora,
            )?;
            let aceito = matches!(
                &resultado,
                ResultadoEmissao::Aceita { estado, .. }
                    if stop_aceito(*estado) || *estado == EstadoOrdem::Preenchida
            );
            if !aceito {
                rel.alertas.push((
                    s.clone(),
                    format!(
                        "stop na corretora não aceito ({resultado:?}); a vigia local continua e \
                         nada é reenviado"
                    ),
                ));
            }
            rel.eventos.push(Evento::StopCorretora {
                simbolo: s,
                qtd,
                disparo: pr.stop,
                resultado,
            });
        }
        Ok(())
    }

    /// Depois da saída preenchida: cancela o stop na corretora da posição, só pelo id dele.
    fn cancelar_stop(
        &mut self,
        rel: &mut RelatorioCiclo,
        p: &PosicaoAberta,
        agora: DateTime<Utc>,
    ) -> Result<(), ErroMotor> {
        let Some(g) = self.banco.stop_da_entrada(&p.decision_id_entrada)? else {
            return Ok(());
        };
        if !stop_aceito(g.intencao.estado()) {
            return Ok(());
        }
        let resultado = cancelar(
            self.banco,
            self.exchange,
            &self.cfg.venue,
            g.intencao.decision_id(),
            agora,
        )?;
        if !matches!(resultado, ResultadoCancelamento::Cancelada { .. }) {
            rel.alertas.push((
                p.simbolo.clone(),
                format!(
                    "stop na corretora não cancelado ({resultado:?}): o símbolo não recebe \
                     entradas enquanto ele estiver vivo (nada é reenviado)"
                ),
            ));
        }
        rel.eventos.push(Evento::CancelamentoStop {
            simbolo: p.simbolo.clone(),
            resultado,
        });
        Ok(())
    }

    /// R17: `PREPARADA` mais velha que o prazo vai para `CANCELADA` com motivo.
    fn descartar_velhas(&mut self, agora: DateTime<Utc>) -> Result<Vec<DecisionId>, ErroMotor> {
        let mut feitas = Vec::new();
        for g in self
            .banco
            .intencoes_nos_estados(&[EstadoOrdem::Preparada])?
        {
            let i = &g.intencao;
            if g.venue != self.cfg.venue
                || i.ambiente() != self.cfg.ambiente
                || i.conta() != self.cfg.conta
                || agora - i.criada_em() <= self.cfg.prazo_preparada
            {
                continue;
            }
            let motivo = format!(
                "PREPARADA desde {} (prazo {} s): decisão velha, nada foi enviado",
                crate::emissor::instante_texto(i.criada_em()),
                self.cfg.prazo_preparada.num_seconds()
            );
            if self
                .banco
                .descartar_preparada(i.decision_id(), &motivo, agora)?
            {
                feitas.push(i.decision_id().clone());
            }
        }
        Ok(feitas)
    }

    fn posicoes(&self) -> Result<BTreeMap<Simbolo, PosicaoAberta>, ErroMotor> {
        Ok(self
            .banco
            .posicoes_abertas(
                &self.cfg.venue,
                self.cfg.ambiente,
                &self.cfg.conta,
                self.cfg.mercado,
            )?
            .into_iter()
            .map(|p| (p.simbolo.clone(), p))
            .collect())
    }

    /// Spot: cotação livre + posições do robô ao último preço (ou ao de entrada, sem preço).
    /// Futuros: saldo da moeda de margem (livre + bloqueado) + PnL não realizado das posições do
    /// robô à marcação (sem marcação, zero).
    fn capital(
        &self,
        posicoes: &BTreeMap<Simbolo, PosicaoAberta>,
        precos: &BTreeMap<Simbolo, Decimal>,
    ) -> Option<Decimal> {
        let saldos = self.exchange.saldos().ok()?;
        let saldo = saldos.iter().find(|s| s.ativo == self.cfg.moeda_cotacao);
        if self.cfg.mercado == Mercado::Futuros {
            let carteira = saldo.map_or(Decimal::ZERO, |s| s.livre + s.bloqueado);
            return Some(posicoes.values().fold(carteira, |a, p| {
                let preco = precos.get(&p.simbolo).copied().unwrap_or(p.entrada);
                a + Decimal::from(p.lado.sinal()) * p.qtd * (preco - p.entrada)
            }));
        }
        let livre = saldo.map_or(Decimal::ZERO, |s| s.livre);
        Some(
            posicoes
                .values()
                .map(|p| p.qtd * precos.get(&p.simbolo).copied().unwrap_or(p.entrada))
                .fold(livre, |a, b| a + b),
        )
    }

    /// Há saída do símbolo (do lado `lado`) que ainda pode executar? O stop na corretora não
    /// conta: ele fica vivo enquanto a posição existe.
    fn saida_viva(&self, s: &Simbolo, lado: LadoOrdem) -> Result<bool, ErroMotor> {
        Ok(self
            .banco
            .intencoes_nos_estados(&SAIDA_VIVA)?
            .iter()
            .any(|g| {
                let i = &g.intencao;
                g.venue == self.cfg.venue
                    && i.ambiente() == self.cfg.ambiente
                    && i.conta() == self.cfg.conta
                    && i.mercado() == self.cfg.mercado
                    && i.simbolo() == s
                    && i.lado() == lado
                    && !matches!(i.tipo(), TipoOrdem::StopMercado { .. })
            }))
    }

    /// Fecha a posição (quantizada para baixo; `reduceOnly` em futuros). Devolve `true` só se a
    /// ordem foi preenchida: recusada, incerta ou parcial, a posição continua contando. Em
    /// futuros, preenchida, cancela o stop na corretora pelo id dele.
    #[allow(clippy::too_many_arguments)]
    fn sair(
        &mut self,
        rel: &mut RelatorioCiclo,
        p: &PosicaoAberta,
        candle_em: DateTime<Utc>,
        f: Finalidade,
        motivo: MotivoSaida,
        preco: Decimal,
        agora: DateTime<Utc>,
    ) -> Result<bool, ErroMotor> {
        let lado = p.lado.ordem_fechamento();
        if self.saida_viva(&p.simbolo, lado)? {
            Self::ignorar(rel, &p.simbolo, "saída anterior ainda sem desfecho");
            return Ok(false);
        }
        let regras = match self.exchange.regras_simbolo(&p.simbolo) {
            Ok(r) => r,
            Err(e) => {
                Self::ignorar(rel, &p.simbolo, format!("sem regras para a saída: {e}"));
                return Ok(false);
            }
        };
        let qtd = match regras.quantizar_qtd(p.qtd) {
            Ok(q) => q,
            Err(e) => {
                Self::ignorar(rel, &p.simbolo, format!("posição não vendável: {e}"));
                return Ok(false);
            }
        };
        let futuros = self.cfg.mercado == Mercado::Futuros;
        let pedido = PedidoEmissao {
            decisao: self.decisao(&p.simbolo, candle_em, lado, f),
            tipo: TipoOrdem::Mercado,
            qtd,
            reduzir_apenas: futuros,
            versao_politica: self.cfg.politica.versao().to_string(),
            reserva: None,
        };
        let resultado = emitir(self.banco, self.exchange, &self.cfg.venue, &pedido, agora)?;
        let preenchida = matches!(
            resultado,
            ResultadoEmissao::Aceita {
                estado: EstadoOrdem::Preenchida,
                ..
            }
        );
        rel.eventos.push(Evento::Saida {
            simbolo: p.simbolo.clone(),
            motivo,
            preco,
            qtd,
            resultado,
        });
        if preenchida && futuros {
            self.cancelar_stop(rel, p, agora)?;
        }
        Ok(preenchida)
    }

    #[allow(clippy::too_many_arguments)]
    fn entrar(
        &mut self,
        rel: &mut RelatorioCiclo,
        s: &Simbolo,
        lado: Lado,
        candle_em: DateTime<Utc>,
        preco: Decimal,
        capital: Option<Decimal>,
        dia: Option<&DiaRisco>,
        posicoes_abertas: usize,
        agora: DateTime<Utc>,
    ) -> Result<(), ErroMotor> {
        let (Some(capital), Some(dia)) = (capital, dia) else {
            Self::ignorar(
                rel,
                s,
                "sem saldos: capital desconhecido, entrada não decidida",
            );
            return Ok(());
        };
        let futuros = self.cfg.mercado == Mercado::Futuros;
        if futuros {
            if self.stop_vivo(s)? {
                Self::ignorar(rel, s, "stop anterior do robô ainda vivo na corretora");
                return Ok(());
            }
            if !self.preparar(rel, s, agora)? {
                return Ok(());
            }
        }
        let regras = match self.exchange.regras_simbolo(s) {
            Ok(r) => r,
            Err(e) => {
                Self::ignorar(rel, s, format!("sem regras para a entrada: {e}"));
                return Ok(());
            }
        };
        let alavancagem = Decimal::from(self.cfg.alavancagem);
        let bruta = tamanho_posicao(capital, preco, &self.cfg.risco, alavancagem);
        let qtd = match regras.quantizar_qtd(bruta) {
            Ok(q) => q,
            Err(e) => {
                Self::ignorar(rel, s, format!("entrada fora das regras: {e}"));
                return Ok(());
            }
        };
        if let Err(e) = regras.conferir_nocional(qtd, preco) {
            Self::ignorar(rel, s, format!("entrada fora das regras: {e}"));
            return Ok(());
        }
        let (mut stop, mut alvo) = precos_saida(preco, lado, &self.cfg.risco);
        if futuros {
            // O disparo vai para a corretora: no passo de preço, para o lado da entrada (perda
            // nunca maior que a do perfil).
            let comprado = lado == Lado::Comprado;
            stop = regras.preco_no_passo(stop, comprado);
            alvo = alvo.map(|a| regras.preco_no_passo(a, !comprado));
            let (stop_ok, alvo_ok) = match lado {
                Lado::Comprado => (stop < preco, alvo.is_none_or(|a| a > preco)),
                Lado::Vendido => (stop > preco, alvo.is_none_or(|a| a < preco)),
            };
            if stop <= Decimal::ZERO || !stop_ok || !alvo_ok {
                Self::ignorar(rel, s, "stop ou alvo no passo de preço cai na entrada");
                return Ok(());
            }
        }
        let protecao = Protecao { stop, alvo };
        // Futuros: a reserva é a margem (no spot, alavancagem 1: o valor todo).
        let valor = qtd * preco / alavancagem;
        let pedido = PedidoEmissao {
            decisao: self.decisao(s, candle_em, lado.ordem_abertura(), Finalidade::Entrada),
            tipo: TipoOrdem::Mercado,
            qtd,
            reduzir_apenas: false,
            versao_politica: self.cfg.politica.versao().to_string(),
            reserva: Some(NovaReserva {
                ativo: self.cfg.moeda_cotacao.clone(),
                valor,
            }),
        };
        let politica = &self.cfg.politica;
        let venue = self.cfg.venue.as_str();
        let moeda = self.cfg.moeda_cotacao.as_str();
        let posicoes = u32::try_from(posicoes_abertas).unwrap_or(u32::MAX);
        let mercado = self.cfg.mercado;
        let decidir = |e: &ExposicaoReservada| {
            let situacao = SituacaoVenue {
                posicoes_abertas: posicoes,
                entradas_pendentes: e.reservas_ativas,
                capital,
                dia: dia.clone(),
                reservado: BTreeMap::from([(moeda.to_owned(), e.reservado)]),
            };
            avaliar(
                politica,
                &situacao,
                &PedidoRisco {
                    venue,
                    mercado,
                    lado,
                    efeito: Efeito::Aumenta,
                    reserva: Some((moeda, valor)),
                    agora,
                },
            )
            .map(|_| ())
        };
        let resultado = emitir_entrada(
            self.banco,
            self.exchange,
            venue,
            &pedido,
            &protecao,
            decidir,
            agora,
        )?;
        rel.eventos.push(Evento::Entrada {
            simbolo: s.clone(),
            preco,
            qtd,
            protecao,
            resultado,
        });
        Ok(())
    }
}
