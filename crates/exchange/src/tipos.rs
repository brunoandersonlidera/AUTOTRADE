//! Tipos trocados com a corretora. Dinheiro, preço e quantidade em `Decimal`.

use std::time::Duration;

use autotrade_dominio::{
    ClientOrderId, Decimal, EstadoOrdem, Intencao, LadoOrdem, Mercado, Simbolo, TipoOrdem,
};
pub use autotrade_dominio::{Fill, Funding};

/// O que vai para a corretora ao criar uma ordem. Sai de uma [`Intencao`] já persistida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PedidoOrdem {
    pub client_order_id: ClientOrderId,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub reduzir_apenas: bool,
}

impl PedidoOrdem {
    pub fn da_intencao(i: &Intencao) -> Self {
        PedidoOrdem {
            client_order_id: i.client_order_id().clone(),
            mercado: i.mercado(),
            simbolo: i.simbolo().clone(),
            lado: i.lado(),
            tipo: i.tipo(),
            qtd: i.qtd(),
            reduzir_apenas: i.reduzir_apenas(),
        }
    }
}

/// Estado de uma ordem segundo a corretora.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EstadoRemoto {
    Aberta,
    Parcial,
    Preenchida,
    Cancelada,
    Expirada,
    Rejeitada,
}

impl EstadoRemoto {
    /// Estado local correspondente (SPEC-003).
    pub fn estado_local(self) -> EstadoOrdem {
        match self {
            EstadoRemoto::Aberta => EstadoOrdem::Aberta,
            EstadoRemoto::Parcial => EstadoOrdem::Parcial,
            EstadoRemoto::Preenchida => EstadoOrdem::Preenchida,
            EstadoRemoto::Cancelada => EstadoOrdem::Cancelada,
            EstadoRemoto::Expirada => EstadoOrdem::Expirada,
            EstadoRemoto::Rejeitada => EstadoOrdem::Rejeitada,
        }
    }

    /// Ordem ainda viva na corretora.
    pub fn viva(self) -> bool {
        matches!(self, EstadoRemoto::Aberta | EstadoRemoto::Parcial)
    }
}

/// Ordem como a corretora a descreve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdemRemota {
    pub client_order_id: ClientOrderId,
    /// Id da ordem na corretora (texto; ids de corretora não são globais, SPEC-004).
    pub id_externo: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub qtd_executada: Decimal,
    pub estado: EstadoRemoto,
}

/// Ordem viva na conta, de qualquer tipo e de qualquer origem (R7b.D2). Serve só para o alerta
/// de ordem manual aberta: nada do robô decide com ela. O client id e o tipo ficam como a
/// corretora mandou (uma `LIMIT` aberta no site entra aqui; em [`OrdemRemota`] ela é erro).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrdemAbertaConta {
    pub client_order_id: String,
    pub id_externo: String,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    /// Tipo como a corretora o nomeia (`LIMIT`, `MARKET`, `STOP_LOSS_LIMIT`…).
    pub tipo: String,
    pub qtd: Decimal,
    pub qtd_executada: Decimal,
    /// Preço limite; `None` em ordem sem preço (a mercado).
    pub preco: Option<Decimal>,
}

impl From<OrdemRemota> for OrdemAbertaConta {
    fn from(o: OrdemRemota) -> Self {
        OrdemAbertaConta {
            client_order_id: o.client_order_id.como_str().to_owned(),
            id_externo: o.id_externo,
            simbolo: o.simbolo,
            lado: o.lado,
            tipo: match o.tipo {
                TipoOrdem::Mercado => "MARKET",
                TipoOrdem::StopMercado { .. } => "STOP_MARKET",
            }
            .to_owned(),
            qtd: o.qtd,
            qtd_executada: o.qtd_executada,
            preco: None,
        }
    }
}

/// Resposta de uma criação aceita: a ordem e os fills que vieram junto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaOrdem {
    pub ordem: OrdemRemota,
    pub fills: Vec<Fill>,
}

/// Resposta de um cancelamento aceito.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RespostaCancelamento {
    pub ordem: OrdemRemota,
}

/// Ponto de leitura dos negócios.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cursor {
    /// Desde o primeiro negócio disponível.
    Inicio,
    /// Depois do negócio com este `id_negocio`.
    AposNegocio(String),
}

/// Posição de futuros da conta no símbolo, como a corretora a mostra (modo de posição única:
/// uma posição líquida por símbolo, somando o que o robô e o operador fizeram).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PosicaoCorretora {
    pub simbolo: Simbolo,
    /// Positiva = comprada, negativa = vendida, zero = sem posição.
    pub qtd: Decimal,
    /// Preço médio de entrada; zero sem posição.
    pub entrada: Decimal,
}

/// Configuração do símbolo de futuros como a corretora a devolveu depois da preparação.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreparoFuturos {
    pub alavancagem: u32,
    pub margem_isolada: bool,
}

/// Saldo de um ativo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saldo {
    pub ativo: String,
    pub livre: Decimal,
    pub bloqueado: Decimal,
}

/// Filtros do símbolo (LOT_SIZE, PRICE_FILTER, NOTIONAL na Binance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegrasSimbolo {
    pub simbolo: Simbolo,
    pub qtd_minima: Decimal,
    pub qtd_maxima: Decimal,
    pub passo_qtd: Decimal,
    pub passo_preco: Decimal,
    pub nocional_minimo: Decimal,
}

/// Quantidade que não passa nas regras do símbolo.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroQuantizacao {
    #[error("quantidade {0} não é positiva")]
    NaoPositiva(Decimal),
    #[error("quantidade {qtd} abaixo do mínimo {minimo}")]
    AbaixoDoMinimo { qtd: Decimal, minimo: Decimal },
    #[error("quantidade {qtd} acima do máximo {maximo}")]
    AcimaDoMaximo { qtd: Decimal, maximo: Decimal },
    #[error("quantidade {qtd} fora do passo {passo} (a mais próxima abaixo é {abaixo})")]
    ForaDoPasso {
        qtd: Decimal,
        passo: Decimal,
        abaixo: Decimal,
    },
    #[error("valor {nocional} abaixo do mínimo {minimo}")]
    NocionalAbaixoDoMinimo { nocional: Decimal, minimo: Decimal },
}

impl RegrasSimbolo {
    /// A maior quantidade **≤ `qtd`** que passa nas regras: arredonda para baixo no passo e
    /// nunca aumenta a exposição. Acima do máximo não corta: recusa (um tamanho maior que o
    /// máximo da corretora é erro de cálculo de quem pediu). Passo, mínimo ou máximo zero
    /// desligam a regra, como na Binance. Confere o resultado de novo antes de devolver.
    pub fn quantizar_qtd(&self, qtd: Decimal) -> Result<Decimal, ErroQuantizacao> {
        if qtd <= Decimal::ZERO {
            return Err(ErroQuantizacao::NaoPositiva(qtd));
        }
        let q = self.abaixo_no_passo(qtd);
        if q.is_zero() {
            return Err(ErroQuantizacao::AbaixoDoMinimo {
                qtd: q,
                minimo: self.qtd_minima.max(self.passo_qtd),
            });
        }
        self.conferir_qtd(q)?;
        Ok(q)
    }

    fn abaixo_no_passo(&self, qtd: Decimal) -> Decimal {
        if self.passo_qtd > Decimal::ZERO {
            ((qtd / self.passo_qtd).floor() * self.passo_qtd).normalize()
        } else {
            qtd.normalize()
        }
    }

    /// A quantidade já está nas regras (passo, mínimo e máximo), sem ajuste.
    pub fn conferir_qtd(&self, qtd: Decimal) -> Result<(), ErroQuantizacao> {
        if qtd <= Decimal::ZERO {
            return Err(ErroQuantizacao::NaoPositiva(qtd));
        }
        if self.passo_qtd > Decimal::ZERO && !(qtd % self.passo_qtd).is_zero() {
            return Err(ErroQuantizacao::ForaDoPasso {
                qtd,
                passo: self.passo_qtd,
                abaixo: self.abaixo_no_passo(qtd),
            });
        }
        if qtd < self.qtd_minima {
            return Err(ErroQuantizacao::AbaixoDoMinimo {
                qtd,
                minimo: self.qtd_minima,
            });
        }
        if self.qtd_maxima > Decimal::ZERO && qtd > self.qtd_maxima {
            return Err(ErroQuantizacao::AcimaDoMaximo {
                qtd,
                maximo: self.qtd_maxima,
            });
        }
        Ok(())
    }

    /// O preço no passo de preço do símbolo (tick), para cima ou para baixo. Passo zero só
    /// normaliza. Usado no disparo do stop que vai para a corretora (R8.D3).
    pub fn preco_no_passo(&self, preco: Decimal, para_cima: bool) -> Decimal {
        if self.passo_preco <= Decimal::ZERO {
            return preco.normalize();
        }
        let n = preco / self.passo_preco;
        let n = if para_cima { n.ceil() } else { n.floor() };
        (n * self.passo_preco).normalize()
    }

    /// `qtd × preço` alcança o mínimo nocional (zero desliga).
    pub fn conferir_nocional(&self, qtd: Decimal, preco: Decimal) -> Result<(), ErroQuantizacao> {
        let nocional = qtd * preco;
        if nocional < self.nocional_minimo {
            return Err(ErroQuantizacao::NocionalAbaixoDoMinimo {
                nocional,
                minimo: self.nocional_minimo,
            });
        }
        Ok(())
    }
}

/// Erro ao criar ou cancelar ordem. Nenhuma variante autoriza reenvio automático.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroEnvio {
    /// Recusa definitiva da corretora (filtro, saldo, ordem duplicada) → `REJEITADA`.
    #[error("rejeitada pela corretora (código {codigo}): {motivo}")]
    Rejeitada { codigo: i64, motivo: String },
    /// Timeout, -1007, 5xx: a ordem pode ou não existir → `INCERTA` e reconciliação.
    #[error("resultado desconhecido: {0}")]
    ResultadoDesconhecido(String),
    /// 429/418: nada foi enviado; quem decide se e quando tentar é o operador ou o próximo ciclo.
    #[error("limite de taxa; tentar após {tentar_apos:?}")]
    LimiteTaxa { tentar_apos: Duration },
}

/// Erro ao consultar. Consulta que falha é inconclusiva, nunca "não existe".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ErroConsulta {
    #[error("corretora indisponível: {0}")]
    Indisponivel(String),
    #[error("limite de taxa; tentar após {tentar_apos:?}")]
    LimiteTaxa { tentar_apos: Duration },
    #[error("cursor de negócios desconhecido: {0:?}")]
    CursorInvalido(String),
    #[error("símbolo sem dados: {0}")]
    SimboloDesconhecido(Simbolo),
    /// A implementação não tem esta consulta (ex.: preço de marcação no adaptador spot).
    #[error("consulta não suportada: {0}")]
    NaoSuportada(String),
}

#[cfg(test)]
mod testes {
    use super::*;

    fn d(s: &str) -> Decimal {
        s.parse().unwrap()
    }

    fn regras(min: &str, max: &str, passo: &str, nocional: &str) -> RegrasSimbolo {
        RegrasSimbolo {
            simbolo: Simbolo::novo("BTC", "USDT").unwrap(),
            qtd_minima: d(min),
            qtd_maxima: d(max),
            passo_qtd: d(passo),
            passo_preco: d("0.01"),
            nocional_minimo: d(nocional),
        }
    }

    #[test]
    fn quantizar_arredonda_para_baixo_no_passo() {
        let r = regras("0.00001", "9000", "0.00001", "5");
        assert_eq!(r.quantizar_qtd(d("0.0012345")).unwrap(), d("0.00123"));
        assert_eq!(r.quantizar_qtd(d("0.00123999")).unwrap(), d("0.00123"));
        assert_eq!(r.quantizar_qtd(d("0.00123")).unwrap(), d("0.00123"));
        assert_eq!(r.quantizar_qtd(d("9000")).unwrap(), d("9000"));
        // Nunca aumenta.
        for q in ["0.0000199", "1.234567891", "12.3", "0.00001"] {
            let x = r.quantizar_qtd(d(q)).unwrap();
            assert!(x <= d(q), "{q} → {x}");
            assert!(d(q) - x < r.passo_qtd);
        }
        // Passo 1 e 0.1.
        assert_eq!(
            regras("1", "100", "1", "0")
                .quantizar_qtd(d("7.9"))
                .unwrap(),
            d("7")
        );
        assert_eq!(
            regras("0.1", "100", "0.1", "0")
                .quantizar_qtd(d("0.19"))
                .unwrap(),
            d("0.1")
        );
    }

    #[test]
    fn quantizar_recusa_abaixo_do_minimo_acima_do_maximo_e_nao_positiva() {
        let r = regras("0.001", "10", "0.001", "0");
        assert_eq!(
            r.quantizar_qtd(d("0.0009")),
            Err(ErroQuantizacao::AbaixoDoMinimo {
                qtd: d("0"),
                minimo: d("0.001")
            })
        );
        assert_eq!(
            r.quantizar_qtd(d("10.5")),
            Err(ErroQuantizacao::AcimaDoMaximo {
                qtd: d("10.5"),
                maximo: d("10")
            })
        );
        assert_eq!(
            r.quantizar_qtd(d("0")),
            Err(ErroQuantizacao::NaoPositiva(d("0")))
        );
        assert!(r.quantizar_qtd(d("-1")).is_err());
        // Mínimo maior que o passo: 0.0015 vira 0.001 (passa); 0.0025 com mínimo 0.003 não.
        let r = regras("0.003", "10", "0.001", "0");
        assert_eq!(
            r.quantizar_qtd(d("0.0025")),
            Err(ErroQuantizacao::AbaixoDoMinimo {
                qtd: d("0.002"),
                minimo: d("0.003")
            })
        );
    }

    #[test]
    fn zero_desliga_passo_e_maximo() {
        let r = regras("0", "0", "0", "0");
        assert_eq!(r.quantizar_qtd(d("123.456789")).unwrap(), d("123.456789"));
        assert_eq!(r.conferir_qtd(d("99999999")), Ok(()));
    }

    #[test]
    fn conferir_qtd_nao_ajusta() {
        let r = regras("0.00001", "9000", "0.00001", "5");
        assert_eq!(r.conferir_qtd(d("0.00123")), Ok(()));
        assert_eq!(
            r.conferir_qtd(d("0.0012345")),
            Err(ErroQuantizacao::ForaDoPasso {
                qtd: d("0.0012345"),
                passo: d("0.00001"),
                abaixo: d("0.00123")
            })
        );
        assert!(matches!(
            r.conferir_qtd(d("0.000001")),
            Err(ErroQuantizacao::ForaDoPasso { .. })
        ));
        assert!(matches!(
            r.conferir_qtd(d("9000.00001")),
            Err(ErroQuantizacao::AcimaDoMaximo { .. })
        ));
        assert!(matches!(
            regras("0.01", "1", "0.001", "0").conferir_qtd(d("0.009")),
            Err(ErroQuantizacao::AbaixoDoMinimo { .. })
        ));
    }

    #[test]
    fn preco_no_passo_arredonda_para_o_lado_pedido() {
        let r = regras("0", "0", "0", "0");
        assert_eq!(r.preco_no_passo(d("48123.456"), true), d("48123.46"));
        assert_eq!(r.preco_no_passo(d("48123.456"), false), d("48123.45"));
        assert_eq!(r.preco_no_passo(d("48123.45"), true), d("48123.45"));
        assert_eq!(r.preco_no_passo(d("48123.45"), false), d("48123.45"));
        let mut sem = r.clone();
        sem.passo_preco = d("0");
        assert_eq!(sem.preco_no_passo(d("1.2300"), true), d("1.23"));
        let mut meio = r;
        meio.passo_preco = d("0.5");
        assert_eq!(meio.preco_no_passo(d("10.2"), true), d("10.5"));
        assert_eq!(meio.preco_no_passo(d("10.2"), false), d("10"));
    }

    #[test]
    fn nocional_minimo() {
        let r = regras("0.00001", "9000", "0.00001", "5");
        assert_eq!(r.conferir_nocional(d("0.0001"), d("50000")), Ok(()));
        assert_eq!(
            r.conferir_nocional(d("0.0001"), d("49999.99")),
            Err(ErroQuantizacao::NocionalAbaixoDoMinimo {
                nocional: d("4.999999"),
                minimo: d("5")
            })
        );
        assert_eq!(
            regras("0", "0", "0", "0").conferir_nocional(d("0.0001"), d("1")),
            Ok(())
        );
    }
}
