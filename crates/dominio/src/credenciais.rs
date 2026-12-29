//! Chaves da API. Lidas só de variáveis de ambiente ou do texto de um `.env`, nunca do TOML.
//!
//! [`Segredo`] e [`Credenciais`] não implementam `Display` nem `Serialize`, e o `Debug` não
//! mostra o valor. O valor só sai por [`Segredo::expor`], para assinar requisições.
//! Este módulo não lê arquivos: o binário lê o `.env` e passa o texto.

use std::fmt;

pub const VAR_API_KEY: &str = "BINANCE_API_KEY";
pub const VAR_API_SECRET: &str = "BINANCE_API_SECRET";

/// Texto secreto. `Clone` existe para passar a chave ao adaptador; não há comparação,
/// exibição nem serialização.
#[derive(Clone)]
pub struct Segredo(String);

impl Segredo {
    /// `None` se vazio (mesma regra do Python: chave vazia = sem chave).
    pub fn novo(valor: String) -> Option<Self> {
        if valor.is_empty() {
            None
        } else {
            Some(Segredo(valor))
        }
    }

    /// Único jeito de obter o valor. Use só para assinar; nunca em log.
    pub fn expor(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Segredo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Segredo(<oculto>)")
    }
}

/// Par de chaves da Binance.
#[derive(Clone)]
pub struct Credenciais {
    api_key: Segredo,
    api_secret: Segredo,
}

impl fmt::Debug for Credenciais {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credenciais { api_key: <oculto>, api_secret: <oculto> }")
    }
}

impl Credenciais {
    pub fn api_key(&self) -> &Segredo {
        &self.api_key
    }
    pub fn api_secret(&self) -> &Segredo {
        &self.api_secret
    }

    /// Monta as credenciais a partir de uma função de consulta (ex.: `std::env::var`).
    /// Igual a `carregar_credenciais()` do Python: se faltar qualquer uma, devolve `None`.
    pub fn de_variaveis(ler: impl Fn(&str) -> Option<String>) -> Option<Self> {
        let api_key = Segredo::novo(ler(VAR_API_KEY)?)?;
        let api_secret = Segredo::novo(ler(VAR_API_SECRET)?)?;
        Some(Credenciais {
            api_key,
            api_secret,
        })
    }

    /// Variáveis de ambiente têm prioridade; o `.env` só completa o que falta (como o
    /// `load_dotenv` do Python, que não sobrescreve variáveis existentes).
    pub fn de_ambiente_e_dotenv(
        ambiente: impl Fn(&str) -> Option<String>,
        texto_dotenv: Option<&str>,
    ) -> Option<Self> {
        let dotenv = texto_dotenv.map(ler_dotenv).unwrap_or_default();
        Credenciais::de_variaveis(|k| {
            ambiente(k).filter(|v| !v.is_empty()).or_else(|| {
                dotenv
                    .iter()
                    .find(|(chave, _)| chave == k)
                    .map(|(_, v)| v.clone())
            })
        })
    }
}

/// Lê `CHAVE=valor` por linha; ignora linhas vazias e comentários `#`; aceita o prefixo
/// `export ` e aspas simples ou duplas em volta do valor. A última ocorrência vale.
fn ler_dotenv(texto: &str) -> Vec<(String, String)> {
    let mut pares: Vec<(String, String)> = Vec::new();
    for linha in texto.lines() {
        let l = linha.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let l = l.strip_prefix("export ").unwrap_or(l);
        let Some((k, v)) = l.split_once('=') else {
            continue;
        };
        let (k, mut v) = (k.trim(), v.trim());
        for aspa in ['"', '\''] {
            if v.len() >= 2 && v.starts_with(aspa) && v.ends_with(aspa) {
                v = &v[1..v.len() - 1];
                break;
            }
        }
        pares.retain(|(c, _)| c != k);
        pares.push((k.to_owned(), v.to_owned()));
    }
    pares
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::marker::PhantomData;

    const KEY: &str = "chave-falsa-1234567890";
    const SECRET: &str = "segredo-falso-abcdefghij";

    fn ambiente(pares: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pares
                .iter()
                .find(|(c, _)| *c == k)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn le_das_variaveis() {
        let c =
            Credenciais::de_variaveis(ambiente(&[(VAR_API_KEY, KEY), (VAR_API_SECRET, SECRET)]))
                .unwrap();
        assert_eq!((c.api_key().expor(), c.api_secret().expor()), (KEY, SECRET));
    }

    #[test]
    fn faltando_ou_vazia_da_none() {
        assert!(Credenciais::de_variaveis(ambiente(&[(VAR_API_KEY, KEY)])).is_none());
        assert!(
            Credenciais::de_variaveis(ambiente(&[(VAR_API_KEY, KEY), (VAR_API_SECRET, "")]))
                .is_none()
        );
        assert!(Credenciais::de_variaveis(ambiente(&[])).is_none());
    }

    #[test]
    fn debug_nao_mostra_o_valor() {
        let c =
            Credenciais::de_variaveis(ambiente(&[(VAR_API_KEY, KEY), (VAR_API_SECRET, SECRET)]))
                .unwrap();
        for texto in [
            format!("{c:?}"),
            format!("{c:#?}"),
            format!("{:?}", c.api_key()),
            format!("{:?}", Some(c.clone())),
        ] {
            assert!(
                !texto.contains(KEY) && !texto.contains(SECRET),
                "vazou: {texto}"
            );
            assert!(texto.contains("oculto"));
        }
    }

    // Sonda de trait: o método inerente só existe se T implementar o trait; senão cai no
    // método do trait-padrão, que devolve false.
    struct Sonda<T>(PhantomData<T>);
    trait Nao {
        fn display(&self) -> bool {
            false
        }
        fn serialize(&self) -> bool {
            false
        }
    }
    impl<T> Nao for Sonda<T> {}
    impl<T: fmt::Display> Sonda<T> {
        #[allow(dead_code)]
        fn display(&self) -> bool {
            true
        }
    }
    impl<T: serde::Serialize> Sonda<T> {
        #[allow(dead_code)]
        fn serialize(&self) -> bool {
            true
        }
    }

    #[test]
    fn tipos_das_chaves_nao_implementam_display_nem_serialize() {
        // controle: a sonda detecta os traits quando existem
        assert!(Sonda::<String>(PhantomData).display());
        assert!(Sonda::<String>(PhantomData).serialize());
        assert!(!Sonda::<Segredo>(PhantomData).display());
        assert!(!Sonda::<Segredo>(PhantomData).serialize());
        assert!(!Sonda::<Credenciais>(PhantomData).display());
        assert!(!Sonda::<Credenciais>(PhantomData).serialize());
    }

    #[test]
    fn dotenv_completa_o_ambiente_sem_sobrescrever() {
        let dotenv = format!(
            "# comentário\nexport {VAR_API_KEY}=\"do-arquivo\"\n\n{VAR_API_SECRET}='{SECRET}'\nOUTRA=x\n"
        );
        // só o .env
        let c = Credenciais::de_ambiente_e_dotenv(ambiente(&[]), Some(&dotenv)).unwrap();
        assert_eq!(
            (c.api_key().expor(), c.api_secret().expor()),
            ("do-arquivo", SECRET)
        );
        // a variável de ambiente vence o .env
        let c = Credenciais::de_ambiente_e_dotenv(ambiente(&[(VAR_API_KEY, KEY)]), Some(&dotenv))
            .unwrap();
        assert_eq!(c.api_key().expor(), KEY);
        // sem .env e sem ambiente
        assert!(Credenciais::de_ambiente_e_dotenv(ambiente(&[]), None).is_none());
    }

    #[test]
    fn leitura_do_dotenv() {
        let p = ler_dotenv("A=1\n  B = 2 \n#C=3\nsem_igual\nA=4\nD=\"x=y\"\n");
        assert_eq!(
            p,
            vec![
                ("B".into(), "2".into()),
                ("A".into(), "4".into()),
                ("D".into(), "x=y".into())
            ]
        );
    }
}
