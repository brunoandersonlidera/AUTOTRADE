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
//! Só spot (posição comprada); futuros chegam na R8. Nenhum caminho reenvia uma ordem: uma
//! saída recusada só volta como decisão nova no candle seguinte, se o stop ainda valer.

use std::collections::{BTreeMap, BTreeSet};

use autotrade_armazenamento::{
    Banco, DivergenciaFill, ExposicaoReservada, NovaReserva, PosicaoAberta, Protecao,
};
use autotrade_dominio::config::{ConfigRisco, Timeframe};
use autotrade_dominio::{
    Ambiente, DateTime, Decimal, DecisionId, EstadoOrdem, Lado, LadoOrdem, Mercado, Simbolo, Sinal,
    TipoOrdem, Utc,
};
use autotrade_estrategia::EmaCross;
use autotrade_exchange::Exchange;
use autotrade_risco::{
    DiaRisco, Efeito, PedidoRisco, PoliticaRisco, SituacaoVenue, avaliar, precos_saida,
    tamanho_posicao,
};

use crate::ErroMotor;
use crate::emissor::{
    Decisao, Finalidade, PedidoEmissao, ResultadoEmissao, emitir, emitir_entrada,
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
            self.venue,
            self.ambiente,
            self.conta,
            Mercado::Spot,
            s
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
            mercado: Mercado::Spot,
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
            Mercado::Spot,
            &com_posicao,
            agora,
        )?;

        let mut posicoes = self.posicoes()?;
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
        let mut precos = BTreeMap::new();
        for s in &simbolos {
            match self.exchange.preco(s) {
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
            let motivo = if preco <= pr.stop {
                MotivoSaida::Stop
            } else if pr.alvo.is_some_and(|a| preco >= a) {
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
            match linha.saida.sinal {
                Sinal::Nada => {}
                Sinal::Venda => {
                    if let Some(p) = posicoes.get(&s).cloned()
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
                }
                Sinal::Compra => {
                    if !posicoes.contains_key(&s) && linha.saida.permite_long {
                        self.entrar(
                            &mut rel,
                            &s,
                            candle_em,
                            preco,
                            capital,
                            dia.as_ref(),
                            posicoes.len(),
                            agora,
                        )?;
                    }
                }
            }
            self.banco.gravar_cursor(&chave, &visto, agora)?;
        }
        rel.divergencias = self.banco.divergencias_fill_desde(divergencias_antes)?;
        Ok(rel)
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
                Mercado::Spot,
            )?
            .into_iter()
            .map(|p| (p.simbolo.clone(), p))
            .collect())
    }

    /// Spot: cotação livre + posições do robô ao último preço (ou ao de entrada, sem preço).
    fn capital(
        &self,
        posicoes: &BTreeMap<Simbolo, PosicaoAberta>,
        precos: &BTreeMap<Simbolo, Decimal>,
    ) -> Option<Decimal> {
        let saldos = self.exchange.saldos().ok()?;
        let livre = saldos
            .iter()
            .find(|s| s.ativo == self.cfg.moeda_cotacao)
            .map_or(Decimal::ZERO, |s| s.livre);
        Some(
            posicoes
                .values()
                .map(|p| p.qtd * precos.get(&p.simbolo).copied().unwrap_or(p.entrada))
                .fold(livre, |a, b| a + b),
        )
    }

    /// Há saída do símbolo que ainda pode executar?
    fn saida_viva(&self, s: &Simbolo) -> Result<bool, ErroMotor> {
        Ok(self
            .banco
            .intencoes_nos_estados(&SAIDA_VIVA)?
            .iter()
            .any(|g| {
                let i = &g.intencao;
                g.venue == self.cfg.venue
                    && i.ambiente() == self.cfg.ambiente
                    && i.conta() == self.cfg.conta
                    && i.mercado() == Mercado::Spot
                    && i.simbolo() == s
                    && i.lado() == LadoOrdem::Venda
            }))
    }

    /// Vende a posição (quantizada para baixo). Devolve `true` só se a venda foi preenchida:
    /// recusada, incerta ou parcial, a posição continua contando.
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
        if self.saida_viva(&p.simbolo)? {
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
        let pedido = PedidoEmissao {
            decisao: self.decisao(&p.simbolo, candle_em, LadoOrdem::Venda, f),
            tipo: TipoOrdem::Mercado,
            qtd,
            reduzir_apenas: false,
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
        Ok(preenchida)
    }

    #[allow(clippy::too_many_arguments)]
    fn entrar(
        &mut self,
        rel: &mut RelatorioCiclo,
        s: &Simbolo,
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
        let regras = match self.exchange.regras_simbolo(s) {
            Ok(r) => r,
            Err(e) => {
                Self::ignorar(rel, s, format!("sem regras para a entrada: {e}"));
                return Ok(());
            }
        };
        let bruta = tamanho_posicao(capital, preco, &self.cfg.risco, Decimal::ONE);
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
        let (stop, alvo) = precos_saida(preco, Lado::Comprado, &self.cfg.risco);
        let protecao = Protecao { stop, alvo };
        let valor = qtd * preco;
        let pedido = PedidoEmissao {
            decisao: self.decisao(s, candle_em, LadoOrdem::Compra, Finalidade::Entrada),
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
                    mercado: Mercado::Spot,
                    lado: Lado::Comprado,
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
