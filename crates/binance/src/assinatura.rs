//! Assinatura dos pedidos `SIGNED` (documentação "General API Information", seção de
//! segurança, conferida em 30/12/2026, página modificada em 28/12/2026):
//!
//! - o texto assinado são os parâmetros `nome=valor` unidos por `&`, já com codificação
//!   percentual; aqui todos vão na query string, inclusive em `POST` e `DELETE` (permitido);
//! - HMAC-SHA256 com a chave secreta, em hex (minúsculo aqui; a Binance não diferencia);
//! - o resultado vai no parâmetro `signature`, por último, e a chave da API no cabeçalho
//!   `X-MBX-APIKEY`.
//!
//! Nem a chave, nem a assinatura, nem a query assinada aparecem em mensagens de erro.

use autotrade_dominio::Segredo;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// HMAC-SHA256 de `texto` com o segredo, em hex minúsculo. `None` só se a biblioteca recusar
/// a chave (o HMAC aceita qualquer tamanho; não acontece na prática).
pub fn assinar(segredo: &Segredo, texto: &str) -> Option<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(segredo.expor().as_bytes()).ok()?;
    mac.update(texto.as_bytes());
    Some(hex(&mac.finalize().into_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITOS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(DIGITOS[usize::from(b >> 4)]));
        s.push(char::from(DIGITOS[usize::from(b & 0x0f)]));
    }
    s
}

/// Codificação percentual de um valor: só `A-Z a-z 0-9 - . _ ~` passam; o resto vira `%XX`
/// (UTF-8, maiúsculo). O mesmo texto é assinado e enviado, então não há diferença entre o
/// que a Binance recebe e o que foi assinado.
pub(crate) fn codificar(valor: &str) -> String {
    let mut s = String::with_capacity(valor.len());
    for b in valor.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            s.push(char::from(b));
        } else {
            s.push('%');
            s.push(char::from(b"0123456789ABCDEF"[usize::from(b >> 4)]));
            s.push(char::from(b"0123456789ABCDEF"[usize::from(b & 0x0f)]));
        }
    }
    s
}

/// `a=1&b=2`, com os valores codificados, na ordem dada.
pub(crate) fn query(parametros: &[(&str, String)]) -> String {
    parametros
        .iter()
        .map(|(k, v)| format!("{}={}", codificar(k), codificar(v)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn codificacao_percentual() {
        assert_eq!(codificar("BTCUSDT"), "BTCUSDT");
        assert_eq!(codificar("0.00100"), "0.00100");
        assert_eq!(codificar("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(codificar("x:y/z"), "x%3Ay%2Fz");
        assert_eq!(codificar("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(codificar("１"), "%EF%BC%91");
        assert_eq!(
            query(&[("symbol", "BTCUSDT".into()), ("id", "a/b".into())]),
            "symbol=BTCUSDT&id=a%2Fb"
        );
        assert_eq!(query(&[]), "");
    }

    #[test]
    fn hex_minusculo() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    }
}
