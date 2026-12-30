use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ErroDominio;

/// Mercado operado. Spot só opera comprado; futuros (USDⓈ-M) operam comprado e vendido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mercado {
    Spot,
    Futuros,
}

impl Mercado {
    pub fn permite_vendido(self) -> bool {
        matches!(self, Mercado::Futuros)
    }
}

impl fmt::Display for Mercado {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Mercado::Spot => "spot",
            Mercado::Futuros => "futuros",
        })
    }
}

impl FromStr for Mercado {
    type Err = ErroDominio;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "spot" => Ok(Mercado::Spot),
            "futuros" => Ok(Mercado::Futuros),
            _ => Err(ErroDominio::ValorInvalido(format!(
                "mercado deve ser 'spot' ou 'futuros', veio {s:?}"
            ))),
        }
    }
}

/// Ambiente da corretora. O padrão do projeto é `Demo` (testnet/demo da Binance).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ambiente {
    #[default]
    Demo,
    Producao,
}

impl fmt::Display for Ambiente {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Ambiente::Demo => "demo",
            Ambiente::Producao => "producao",
        })
    }
}

/// Lado de uma POSIÇÃO (na referência Python: 1 comprado, -1 vendido).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lado {
    Comprado,
    Vendido,
}

impl Lado {
    /// 1 para comprado, -1 para vendido (mesma convenção do Python).
    pub fn sinal(self) -> i8 {
        match self {
            Lado::Comprado => 1,
            Lado::Vendido => -1,
        }
    }

    pub fn oposto(self) -> Lado {
        match self {
            Lado::Comprado => Lado::Vendido,
            Lado::Vendido => Lado::Comprado,
        }
    }

    /// Lado da ordem que abre a posição.
    pub fn ordem_abertura(self) -> LadoOrdem {
        match self {
            Lado::Comprado => LadoOrdem::Compra,
            Lado::Vendido => LadoOrdem::Venda,
        }
    }

    /// Lado da ordem que fecha a posição.
    pub fn ordem_fechamento(self) -> LadoOrdem {
        self.oposto().ordem_abertura()
    }
}

/// Lado de uma ORDEM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LadoOrdem {
    Compra,
    Venda,
}

/// Par negociado, no formato `BASE/COTACAO` (ex.: `BTC/USDT`). O formato de cada corretora
/// (ex.: `BTCUSDT`) é responsabilidade do adaptador.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Simbolo {
    base: String,
    cotacao: String,
}

fn parte_valida(p: &str) -> bool {
    (1..=20).contains(&p.len())
        && p.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

impl Simbolo {
    pub fn novo(base: &str, cotacao: &str) -> Result<Self, ErroDominio> {
        if parte_valida(base) && parte_valida(cotacao) && base != cotacao {
            Ok(Simbolo {
                base: base.to_owned(),
                cotacao: cotacao.to_owned(),
            })
        } else {
            Err(ErroDominio::SimboloInvalido(format!("{base}/{cotacao}")))
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn cotacao(&self) -> &str {
        &self.cotacao
    }
}

impl FromStr for Simbolo {
    type Err = ErroDominio;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.split_once('/') {
            Some((b, c)) if !c.contains('/') => Simbolo::novo(b, c),
            _ => Err(ErroDominio::SimboloInvalido(s.to_owned())),
        }
    }
}

impl TryFrom<String> for Simbolo {
    type Error = ErroDominio;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        s.parse()
    }
}

impl From<Simbolo> for String {
    fn from(s: Simbolo) -> String {
        s.to_string()
    }
}

impl fmt::Display for Simbolo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.base, self.cotacao)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn simbolo_valido_e_ida_e_volta() {
        let s: Simbolo = "BTC/USDT".parse().unwrap();
        assert_eq!((s.base(), s.cotacao()), ("BTC", "USDT"));
        assert_eq!(s.to_string(), "BTC/USDT");
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(json, "\"BTC/USDT\"");
        assert_eq!(serde_json::from_str::<Simbolo>(&json).unwrap(), s);
        assert!("1000PEPE/USDT".parse::<Simbolo>().is_ok());
    }

    #[test]
    fn simbolo_invalido() {
        for s in [
            "",
            "BTCUSDT",
            "btc/usdt",
            "BTC/",
            "/USDT",
            "BTC/USDT/X",
            "BTC/USDT:USDT",
            "BTC/BTC",
            "BT C/USDT",
        ] {
            assert!(s.parse::<Simbolo>().is_err(), "{s:?} deveria ser rejeitado");
        }
        assert!(serde_json::from_str::<Simbolo>("\"btc/usdt\"").is_err());
    }

    #[test]
    fn mercado_texto() {
        assert_eq!("spot".parse::<Mercado>().unwrap(), Mercado::Spot);
        assert_eq!("futuros".parse::<Mercado>().unwrap(), Mercado::Futuros);
        assert!("margem".parse::<Mercado>().is_err());
        assert!(!Mercado::Spot.permite_vendido());
        assert!(Mercado::Futuros.permite_vendido());
        assert_eq!(
            serde_json::to_string(&Mercado::Futuros).unwrap(),
            "\"futuros\""
        );
    }

    #[test]
    fn lados() {
        assert_eq!(Lado::Comprado.sinal(), 1);
        assert_eq!(Lado::Vendido.sinal(), -1);
        assert_eq!(Lado::Comprado.oposto(), Lado::Vendido);
        assert_eq!(Lado::Comprado.ordem_abertura(), LadoOrdem::Compra);
        assert_eq!(Lado::Comprado.ordem_fechamento(), LadoOrdem::Venda);
        assert_eq!(Lado::Vendido.ordem_abertura(), LadoOrdem::Venda);
        assert_eq!(Lado::Vendido.ordem_fechamento(), LadoOrdem::Compra);
    }
}
