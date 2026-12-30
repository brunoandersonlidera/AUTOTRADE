//! Política de risco por `venue` e a decisão de aceitar ou recusar um pedido (SPEC-002 R4, R5,
//! R8 e P2; SPEC-006, "R5 (risco)").
//!
//! Tudo puro: quem chama lê o banco e a corretora, monta a [`SituacaoVenue`] e pergunta a
//! [`avaliar`]. A reserva atômica (conferir o orçamento e gravar na mesma transação) é da R5.D2.
//!
//! Regras:
//! - Só o **aumento de exposição** é limitado. Saídas e stops sempre passam, mesmo sem política,
//!   com a perda diária atingida ou com o máximo de posições (SPEC-002 R5).
//! - Venue sem política: aumento recusado (P2: faltando limite obrigatório, bloquear).
//! - Aumento sem reserva: recusado. Todo aumento consome orçamento.
//! - Posições contam as abertas **e** as entradas ainda sem desfecho (ordens abertas, incertas
//!   ou em conciliação), para várias entradas no mesmo ciclo não passarem do limite.

use std::collections::BTreeMap;

use autotrade_dominio::config::ConfigRisco;
use autotrade_dominio::{DateTime, Decimal, Lado, Mercado, Utc};
use chrono::NaiveDate;

/// Limites de uma venue (corretora ou rede).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitesVenue {
    max_posicoes_abertas: u32,
    perda_diaria_max_pct: Decimal,
    /// Teto do que pode ficar reservado ao mesmo tempo, por ativo (ex.: `USDT` → 100).
    orcamento: BTreeMap<String, Decimal>,
}

/// Valor de limite fora da faixa aceita (as mesmas faixas da configuração).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroPolitica {
    #[error("max_posicoes_abertas deve ser pelo menos 1")]
    MaxPosicoes,
    #[error("perda_diaria_max_pct deve estar em (0, 100], veio {0}")]
    PerdaDiaria(Decimal),
    #[error("orçamento de {ativo} inválido: {valor} (ativo vazio ou valor negativo)")]
    Orcamento { ativo: String, valor: Decimal },
}

impl LimitesVenue {
    pub fn novo(
        max_posicoes_abertas: u32,
        perda_diaria_max_pct: Decimal,
    ) -> Result<Self, ErroPolitica> {
        if max_posicoes_abertas == 0 {
            return Err(ErroPolitica::MaxPosicoes);
        }
        if perda_diaria_max_pct <= Decimal::ZERO || perda_diaria_max_pct > Decimal::ONE_HUNDRED {
            return Err(ErroPolitica::PerdaDiaria(perda_diaria_max_pct));
        }
        Ok(LimitesVenue {
            max_posicoes_abertas,
            perda_diaria_max_pct,
            orcamento: BTreeMap::new(),
        })
    }

    /// Os limites de `[risco]` da configuração, ainda sem orçamento.
    pub fn da_config(r: &ConfigRisco) -> Result<Self, ErroPolitica> {
        Self::novo(r.max_posicoes_abertas, r.perda_diaria_max_pct)
    }

    /// Define o orçamento de um ativo. Ativo sem orçamento não pode ser reservado.
    pub fn com_orcamento(
        mut self,
        ativo: impl Into<String>,
        valor: Decimal,
    ) -> Result<Self, ErroPolitica> {
        let ativo = ativo.into();
        if ativo.is_empty() || valor < Decimal::ZERO {
            return Err(ErroPolitica::Orcamento { ativo, valor });
        }
        self.orcamento.insert(ativo, valor);
        Ok(self)
    }

    pub fn max_posicoes_abertas(&self) -> u32 {
        self.max_posicoes_abertas
    }

    pub fn perda_diaria_max_pct(&self) -> Decimal {
        self.perda_diaria_max_pct
    }

    pub fn orcamento(&self, ativo: &str) -> Option<Decimal> {
        self.orcamento.get(ativo).copied()
    }
}

/// Política versionada: a versão vai em cada aprovação, para a auditoria saber qual valeu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoliticaRisco {
    versao: u32,
    venues: BTreeMap<String, LimitesVenue>,
}

impl PoliticaRisco {
    pub fn nova(versao: u32) -> Self {
        PoliticaRisco {
            versao,
            venues: BTreeMap::new(),
        }
    }

    pub fn com_venue(mut self, venue: impl Into<String>, limites: LimitesVenue) -> Self {
        self.venues.insert(venue.into(), limites);
        self
    }

    pub fn versao(&self) -> u32 {
        self.versao
    }

    pub fn limites(&self, venue: &str) -> Option<&LimitesVenue> {
        self.venues.get(venue)
    }
}

/// Capital no início do dia UTC, base da perda diária (SPEC-002 R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiaRisco {
    pub dia: NaiveDate,
    pub capital_inicio: Decimal,
}

impl DiaRisco {
    /// No primeiro ciclo de cada dia UTC grava o capital do momento, como `robo.py`.
    ///
    /// Diferença deliberada da referência: com o relógio voltando para um dia anterior ao
    /// gravado, mantém o registro em vez de trocar a base (trocar afrouxaria o limite depois de
    /// uma perda). [`avaliar`] recusa aumentos enquanto o dia gravado não for o de hoje.
    ///
    /// Esta é a regra pura. Ao vivo, a base vem do banco (`Banco::base_do_dia`, mesma regra),
    /// para um reinício no mesmo dia não trocar a base (SPEC-002 P8).
    pub fn atualizar(anterior: Option<&DiaRisco>, agora: DateTime<Utc>, capital: Decimal) -> Self {
        let hoje = agora.date_naive();
        match anterior {
            Some(d) if hoje <= d.dia => d.clone(),
            _ => DiaRisco {
                dia: hoje,
                capital_inicio: capital,
            },
        }
    }

    /// `capital < capital_inicio × (1 − pct/100)`, a mesma conta (e o mesmo `<`) de `robo.py`.
    pub fn perda_atingida(&self, capital: Decimal, perda_diaria_max_pct: Decimal) -> bool {
        capital < self.capital_inicio * (Decimal::ONE - perda_diaria_max_pct / Decimal::ONE_HUNDRED)
    }
}

/// O que se sabe da venue no momento do pedido.
#[derive(Debug, Clone, PartialEq)]
pub struct SituacaoVenue {
    pub posicoes_abertas: u32,
    /// Entradas sem desfecho: ordens abertas sem fill, em envio, incertas ou em conciliação.
    pub entradas_pendentes: u32,
    /// Capital estimado agora, na moeda do `capital_inicio` do dia.
    pub capital: Decimal,
    pub dia: DiaRisco,
    /// Orçamento comprometido, por ativo (SPEC-002 P7): o que as reservas ainda esperam
    /// executar **mais** o convertido de posições abertas. O convertido só sai daqui com os
    /// fills de saída (`Banco::exposicao_reservada`, campo `reservado`).
    pub reservado: BTreeMap<String, Decimal>,
}

/// Se o pedido aumenta ou reduz a exposição.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Efeito {
    /// Entrada.
    Aumenta,
    /// Saída ou stop.
    Reduz,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PedidoRisco<'a> {
    pub venue: &'a str,
    pub mercado: Mercado,
    /// Lado da posição que o pedido abre (para `Aumenta`) ou fecha (para `Reduz`).
    pub lado: Lado,
    pub efeito: Efeito,
    /// Ativo e valor a reservar. Obrigatório para `Aumenta`.
    pub reserva: Option<(&'a str, Decimal)>,
    pub agora: DateTime<Utc>,
}

/// Pedido aceito, com a versão da política que o aceitou.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aprovacao {
    pub versao_politica: u32,
}

/// Motivo da recusa. Só aumentos de exposição são recusados.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Recusa {
    #[error("venue {0} sem política de risco: aumento de exposição bloqueado")]
    SemPolitica(String),
    #[error("spot não abre posição vendida")]
    VendidoNoSpot,
    #[error("aumento de exposição sem reserva")]
    SemReserva,
    #[error("reserva inválida: {ativo} {valor}")]
    ReservaInvalida { ativo: String, valor: Decimal },
    #[error("dia de risco desatualizado: gravado {gravado}, hoje {hoje}")]
    DiaDesatualizado { gravado: NaiveDate, hoje: NaiveDate },
    #[error(
        "perda diária atingida: capital {capital}, início do dia {inicio}, limite {limite_pct}%"
    )]
    PerdaDiaria {
        capital: Decimal,
        inicio: Decimal,
        limite_pct: Decimal,
    },
    #[error("máximo de posições: {ocupadas} de {limite} (abertas + entradas pendentes)")]
    MaxPosicoes { ocupadas: u32, limite: u32 },
    #[error("sem orçamento para {0} nesta venue")]
    SemOrcamento(String),
    #[error(
        "orçamento de {ativo} insuficiente: {reservado} reservado + {pedido} pedido > {orcamento}"
    )]
    OrcamentoInsuficiente {
        ativo: String,
        orcamento: Decimal,
        reservado: Decimal,
        pedido: Decimal,
    },
}

/// Decide o pedido. As conferências seguem a ordem das variantes de [`Recusa`]; a primeira que
/// falha é devolvida.
pub fn avaliar(
    politica: &PoliticaRisco,
    situacao: &SituacaoVenue,
    pedido: &PedidoRisco<'_>,
) -> Result<Aprovacao, Recusa> {
    let aprovacao = Aprovacao {
        versao_politica: politica.versao,
    };
    if pedido.efeito == Efeito::Reduz {
        return Ok(aprovacao);
    }
    let limites = politica
        .limites(pedido.venue)
        .ok_or_else(|| Recusa::SemPolitica(pedido.venue.to_owned()))?;
    if pedido.mercado == Mercado::Spot && pedido.lado == Lado::Vendido {
        return Err(Recusa::VendidoNoSpot);
    }
    let (ativo, valor) = pedido.reserva.ok_or(Recusa::SemReserva)?;
    if ativo.is_empty() || valor <= Decimal::ZERO {
        return Err(Recusa::ReservaInvalida {
            ativo: ativo.to_owned(),
            valor,
        });
    }
    let hoje = pedido.agora.date_naive();
    if situacao.dia.dia != hoje {
        return Err(Recusa::DiaDesatualizado {
            gravado: situacao.dia.dia,
            hoje,
        });
    }
    if situacao
        .dia
        .perda_atingida(situacao.capital, limites.perda_diaria_max_pct)
    {
        return Err(Recusa::PerdaDiaria {
            capital: situacao.capital,
            inicio: situacao.dia.capital_inicio,
            limite_pct: limites.perda_diaria_max_pct,
        });
    }
    let ocupadas = situacao
        .posicoes_abertas
        .saturating_add(situacao.entradas_pendentes);
    if ocupadas >= limites.max_posicoes_abertas {
        return Err(Recusa::MaxPosicoes {
            ocupadas,
            limite: limites.max_posicoes_abertas,
        });
    }
    let orcamento = limites
        .orcamento(ativo)
        .ok_or_else(|| Recusa::SemOrcamento(ativo.to_owned()))?;
    let reservado = situacao
        .reservado
        .get(ativo)
        .copied()
        .unwrap_or(Decimal::ZERO);
    // `checked_add`: um estouro do Decimal também é "não cabe", nunca pânico.
    match reservado.checked_add(valor) {
        Some(total) if total <= orcamento => Ok(aprovacao),
        _ => Err(Recusa::OrcamentoInsuficiente {
            ativo: ativo.to_owned(),
            orcamento,
            reservado,
            pedido: valor,
        }),
    }
}

#[cfg(test)]
mod testes;
