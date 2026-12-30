//! Conversões entre os tipos do domínio e o texto gravado. Decimais e instantes são TEXT: o
//! decimal exato (`Decimal::to_string`) e RFC 3339 em UTC com nanossegundos.

use autotrade_dominio::{
    Ambiente, DateTime, Decimal, EstadoOrdem, LadoOrdem, Mercado, Simbolo, Utc,
};
use chrono::SecondsFormat;

use crate::ErroArmazenamento;

fn corrompido(o_que: &str, valor: &str) -> ErroArmazenamento {
    ErroArmazenamento::Corrompido(format!("{o_que}: {valor:?}"))
}

pub(crate) fn instante(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Nanos, true)
}

pub(crate) fn ler_instante(s: &str) -> Result<DateTime<Utc>, ErroArmazenamento> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .map_err(|_| corrompido("instante", s))
}

pub(crate) fn ler_decimal(s: &str) -> Result<Decimal, ErroArmazenamento> {
    s.parse().map_err(|_| corrompido("decimal", s))
}

pub(crate) fn ambiente(a: Ambiente) -> &'static str {
    match a {
        Ambiente::Demo => "demo",
        Ambiente::Producao => "producao",
    }
}

pub(crate) fn ler_ambiente(s: &str) -> Result<Ambiente, ErroArmazenamento> {
    match s {
        "demo" => Ok(Ambiente::Demo),
        "producao" => Ok(Ambiente::Producao),
        _ => Err(corrompido("ambiente", s)),
    }
}

pub(crate) fn mercado(m: Mercado) -> &'static str {
    match m {
        Mercado::Spot => "spot",
        Mercado::Futuros => "futuros",
    }
}

pub(crate) fn ler_mercado(s: &str) -> Result<Mercado, ErroArmazenamento> {
    s.parse().map_err(|_| corrompido("mercado", s))
}

pub(crate) fn lado(l: LadoOrdem) -> &'static str {
    match l {
        LadoOrdem::Compra => "compra",
        LadoOrdem::Venda => "venda",
    }
}

pub(crate) fn ler_lado(s: &str) -> Result<LadoOrdem, ErroArmazenamento> {
    match s {
        "compra" => Ok(LadoOrdem::Compra),
        "venda" => Ok(LadoOrdem::Venda),
        _ => Err(corrompido("lado", s)),
    }
}

pub(crate) fn ler_estado(s: &str) -> Result<EstadoOrdem, ErroArmazenamento> {
    EstadoOrdem::TODOS
        .into_iter()
        .find(|e| e.nome() == s)
        .ok_or_else(|| corrompido("estado", s))
}

pub(crate) fn ler_simbolo(s: &str) -> Result<Simbolo, ErroArmazenamento> {
    s.parse().map_err(|_| corrompido("símbolo", s))
}
