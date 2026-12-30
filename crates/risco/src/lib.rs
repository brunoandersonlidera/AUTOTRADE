//! Tamanho de posição, stop, limites e reserva. Sem I/O, tudo em [`Decimal`].
//!
//! - [`tamanho_posicao`] e [`precos_saida`]: iguais a `referencia/python/robo/risco.py` (R3.D1;
//!   o backtest usa as duas).
//! - [`limites`]: política por `venue`, máximo de posições, perda diária, orçamento e a decisão
//!   [`avaliar`] (R5.D1). A reserva atômica no banco é da R5.D2.

pub mod limites;

pub use limites::{
    Aprovacao, DiaRisco, Efeito, ErroPolitica, LimitesVenue, PedidoRisco, PoliticaRisco, Recusa,
    SituacaoVenue, avaliar,
};

use autotrade_dominio::config::ConfigRisco;
use autotrade_dominio::{Decimal, Lado};

/// Quantidade (em moeda base) para que, se o stop for atingido, a perda seja cerca de
/// `risco_por_operacao_pct` do capital, limitada por `max_alocacao_por_posicao_pct` vezes a
/// alavancagem (1 no spot). Nunca negativa; capital, preço ou stop não positivos dão zero.
pub fn tamanho_posicao(
    capital: Decimal,
    preco: Decimal,
    risco: &ConfigRisco,
    alavancagem: Decimal,
) -> Decimal {
    let cem = Decimal::ONE_HUNDRED;
    if preco <= Decimal::ZERO || risco.stop_loss_pct <= Decimal::ZERO {
        return Decimal::ZERO;
    }
    let stop = risco.stop_loss_pct / cem;
    let risco_valor = capital * risco.risco_por_operacao_pct / cem;
    let nocional = risco_valor / stop;
    let teto = capital * risco.max_alocacao_por_posicao_pct / cem * alavancagem;
    (nocional.min(teto) / preco).max(Decimal::ZERO)
}

/// Preço do stop e do alvo (se houver `take_profit_pct`) a partir do preço de entrada.
/// Comprado: stop abaixo, alvo acima; vendido: o contrário.
pub fn precos_saida(
    entrada: Decimal,
    lado: Lado,
    risco: &ConfigRisco,
) -> (Decimal, Option<Decimal>) {
    let cem = Decimal::ONE_HUNDRED;
    let s = Decimal::from(lado.sinal());
    let stop = entrada * (Decimal::ONE - s * risco.stop_loss_pct / cem);
    let alvo = risco
        .take_profit_pct
        .map(|tp| entrada * (Decimal::ONE + s * tp / cem));
    (stop, alvo)
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::str::FromStr;

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn r8(x: Decimal) -> Decimal {
        x.round_dp(8)
    }

    #[test]
    fn tamanho_igual_a_primeira_operacao_da_paridade() {
        // backtest_spot.json, 1ª operação: capital 1000, entrada 154.09701, qtd 1.62235464529779.
        // risco 1 % / stop 3 % = nocional 333,33; teto 25 % = 250 → 250 / 154.09701.
        let q = tamanho_posicao(
            d("1000"),
            d("154.09701"),
            &ConfigRisco::default(),
            Decimal::ONE,
        );
        assert_eq!(r8(q), d("1.62235465"));
    }

    #[test]
    fn nocional_pelo_risco_quando_menor_que_o_teto() {
        // 10 / 0,05 = 200 < teto 250
        let r = ConfigRisco {
            stop_loss_pct: d("5"),
            ..ConfigRisco::default()
        };
        assert_eq!(
            tamanho_posicao(d("1000"), d("100"), &r, Decimal::ONE),
            d("2")
        );
    }

    #[test]
    fn alavancagem_multiplica_o_teto() {
        // futuros 2x: teto 500, nocional pelo risco 333,33… → vale o risco
        let q = tamanho_posicao(d("1000"), d("100"), &ConfigRisco::default(), d("2"));
        assert_eq!(r8(q), d("3.33333333"));
        // com stop 1 %: nocional 1000 > teto 500 → 5
        let r = ConfigRisco {
            stop_loss_pct: d("1"),
            ..ConfigRisco::default()
        };
        assert_eq!(tamanho_posicao(d("1000"), d("100"), &r, d("2")), d("5"));
    }

    #[test]
    fn tamanho_nunca_negativo_nem_com_divisao_por_zero() {
        let r = ConfigRisco::default();
        assert_eq!(
            tamanho_posicao(d("-50"), d("100"), &r, Decimal::ONE),
            Decimal::ZERO
        );
        assert_eq!(
            tamanho_posicao(d("1000"), d("0"), &r, Decimal::ONE),
            Decimal::ZERO
        );
        let mut sem_stop = r.clone();
        sem_stop.stop_loss_pct = Decimal::ZERO;
        assert_eq!(
            tamanho_posicao(d("1000"), d("100"), &sem_stop, Decimal::ONE),
            Decimal::ZERO
        );
    }

    #[test]
    fn precos_de_saida_por_lado() {
        let mut r = ConfigRisco::default();
        assert_eq!(precos_saida(d("100"), Lado::Comprado, &r), (d("97"), None));
        assert_eq!(precos_saida(d("100"), Lado::Vendido, &r), (d("103"), None));
        r.take_profit_pct = Some(d("6"));
        assert_eq!(
            precos_saida(d("100"), Lado::Comprado, &r),
            (d("97"), Some(d("106")))
        );
        assert_eq!(
            precos_saida(d("100"), Lado::Vendido, &r),
            (d("103"), Some(d("94")))
        );
        // stop da 1ª operação da paridade
        assert_eq!(
            r8(precos_saida(d("154.09701"), Lado::Comprado, &r).0),
            d("149.47409970")
        );
    }
}
