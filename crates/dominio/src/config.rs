//! Configuração (`config/autotrade.toml`). Mesmos campos e defaults do `config.yaml` da
//! referência Python; validações de `referencia/python/robo/config.py` e algumas a mais
//! (listadas na entrega R1.D2).
//!
//! Este módulo não lê arquivos: recebe o texto. Chaves da API NUNCA ficam aqui (ver
//! [`crate::Credenciais`]); campo desconhecido no TOML é erro, e a mensagem de erro não
//! reproduz o trecho do arquivo.

use std::collections::BTreeMap;
use std::fmt;

use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer};

use crate::{Ambiente, ErroDominio, Mercado, Simbolo};

/// Pares operados: `"auto"` (os N de maior volume) ou uma lista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pares {
    Auto,
    Lista(Vec<Simbolo>),
}

impl<'de> Deserialize<'de> for Pares {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Bruto {
            Texto(String),
            Lista(Vec<String>),
        }
        match Bruto::deserialize(d)? {
            Bruto::Texto(t) if t == "auto" => Ok(Pares::Auto),
            Bruto::Texto(t) => Err(serde::de::Error::custom(format!(
                "pares deve ser \"auto\" ou uma lista, veio {t:?}"
            ))),
            Bruto::Lista(l) => {
                let mut v = Vec::with_capacity(l.len());
                for s in l {
                    v.push(s.parse::<Simbolo>().map_err(serde::de::Error::custom)?);
                }
                Ok(Pares::Lista(v))
            }
        }
    }
}

/// Tempo gráfico. Aceita os intervalos de duração fixa da Binance (o `1M` não é aceito).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeframe {
    texto: &'static str,
    segundos: u32,
}

const TIMEFRAMES: [(&str, u32); 14] = [
    ("1m", 60),
    ("3m", 180),
    ("5m", 300),
    ("15m", 900),
    ("30m", 1_800),
    ("1h", 3_600),
    ("2h", 7_200),
    ("4h", 14_400),
    ("6h", 21_600),
    ("8h", 28_800),
    ("12h", 43_200),
    ("1d", 86_400),
    ("3d", 259_200),
    ("1w", 604_800),
];

impl Timeframe {
    pub fn novo(s: &str) -> Result<Self, ErroDominio> {
        TIMEFRAMES
            .iter()
            .find(|(t, _)| *t == s)
            .map(|&(texto, segundos)| Timeframe { texto, segundos })
            .ok_or_else(|| ErroDominio::ValorInvalido(format!("timeframe não suportado: {s:?}")))
    }
    pub fn segundos(self) -> u32 {
        self.segundos
    }
    pub fn duracao(self) -> chrono::Duration {
        chrono::Duration::seconds(i64::from(self.segundos))
    }
    pub fn como_str(self) -> &'static str {
        self.texto
    }
}

impl fmt::Display for Timeframe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.texto)
    }
}

impl<'de> Deserialize<'de> for Timeframe {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        Timeframe::novo(&s).map_err(serde::de::Error::custom)
    }
}

/// Modo de margem em futuros (mesmo texto do Python/Binance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModoMargem {
    Isolated,
    Cross,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigEstrategia {
    pub ema_rapida: u32,
    pub ema_lenta: u32,
    pub filtro_tendencia: bool,
    pub ema_tendencia: u32,
}

impl Default for ConfigEstrategia {
    fn default() -> Self {
        ConfigEstrategia {
            ema_rapida: 9,
            ema_lenta: 21,
            filtro_tendencia: false,
            ema_tendencia: 200,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigRisco {
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub risco_por_operacao_pct: Decimal,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub stop_loss_pct: Decimal,
    /// Ausente = sai só no cruzamento contrário (no YAML: `null`).
    #[serde(deserialize_with = "decimal_toml::opcional")]
    pub take_profit_pct: Option<Decimal>,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub max_alocacao_por_posicao_pct: Decimal,
    pub max_posicoes_abertas: u32,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub perda_diaria_max_pct: Decimal,
}

impl Default for ConfigRisco {
    fn default() -> Self {
        ConfigRisco {
            risco_por_operacao_pct: Decimal::new(10, 1),
            stop_loss_pct: Decimal::new(30, 1),
            take_profit_pct: None,
            max_alocacao_por_posicao_pct: Decimal::new(25, 0),
            max_posicoes_abertas: 5,
            perda_diaria_max_pct: Decimal::new(50, 1),
        }
    }
}

/// `[futuros.risco]`: todos os campos exigidos (só `take_profit_pct` pode faltar, = sem alvo).
/// Nada vem do `[risco]` do spot nem dos defaults (R8.D1).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RiscoExplicito {
    #[serde(deserialize_with = "decimal_toml::exigido")]
    risco_por_operacao_pct: Decimal,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    stop_loss_pct: Decimal,
    #[serde(default, deserialize_with = "decimal_toml::opcional")]
    take_profit_pct: Option<Decimal>,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    max_alocacao_por_posicao_pct: Decimal,
    max_posicoes_abertas: u32,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    perda_diaria_max_pct: Decimal,
}

fn risco_explicito<'de, D: Deserializer<'de>>(d: D) -> Result<Option<ConfigRisco>, D::Error> {
    let r = RiscoExplicito::deserialize(d)?;
    Ok(Some(ConfigRisco {
        risco_por_operacao_pct: r.risco_por_operacao_pct,
        stop_loss_pct: r.stop_loss_pct,
        take_profit_pct: r.take_profit_pct,
        max_alocacao_por_posicao_pct: r.max_alocacao_por_posicao_pct,
        max_posicoes_abertas: r.max_posicoes_abertas,
        perda_diaria_max_pct: r.perda_diaria_max_pct,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigFuturos {
    pub alavancagem: u32,
    pub modo_margem: ModoMargem,
    pub stop_na_corretora: bool,
    /// Perfil de risco de futuros ao vivo (R8): **sem padrão** e sem herdar o `[risco]` do
    /// spot. Ausente = futuros ao vivo recusado. O backtest segue a referência Python
    /// (paridade) e usa `[risco]`.
    #[serde(deserialize_with = "risco_explicito")]
    pub risco: Option<ConfigRisco>,
    /// Orçamento de futuros por ativo (margem), separado do `[orcamento]` do spot. Sem padrão.
    #[serde(deserialize_with = "decimal_toml::mapa")]
    pub orcamento: BTreeMap<String, Decimal>,
}

impl Default for ConfigFuturos {
    fn default() -> Self {
        ConfigFuturos {
            alavancagem: 2,
            modo_margem: ModoMargem::Isolated,
            stop_na_corretora: true,
            risco: None,
            orcamento: BTreeMap::new(),
        }
    }
}

/// Parâmetros de risco e orçamento que valem para o mercado ao vivo (R8.D1): o `[risco]` e o
/// `[orcamento]` no spot; `[futuros.risco]` e `[futuros.orcamento]` em futuros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Perfil<'a> {
    pub mercado: Mercado,
    pub risco: &'a ConfigRisco,
    pub orcamento: &'a BTreeMap<String, Decimal>,
    /// 1 no spot.
    pub alavancagem: Decimal,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigCustos {
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub taxa_spot_pct: Decimal,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub taxa_futuros_pct: Decimal,
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub slippage_pct: Decimal,
}

impl Default for ConfigCustos {
    fn default() -> Self {
        ConfigCustos {
            taxa_spot_pct: Decimal::new(10, 2),
            taxa_futuros_pct: Decimal::new(5, 2),
            slippage_pct: Decimal::new(5, 2),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigBacktest {
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub capital_inicial: Decimal,
    pub dias: u32,
}

impl Default for ConfigBacktest {
    fn default() -> Self {
        ConfigBacktest {
            capital_inicial: Decimal::new(1000, 0),
            dias: 180,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigPaper {
    #[serde(deserialize_with = "decimal_toml::exigido")]
    pub capital_inicial: Decimal,
    pub intervalo_segundos: u32,
}

impl Default for ConfigPaper {
    fn default() -> Self {
        ConfigPaper {
            capital_inicial: Decimal::new(1000, 0),
            intervalo_segundos: 60,
        }
    }
}

/// Parâmetros do reconciliador e do descarte de `PREPARADA` velha (R7.D3). Não existem no
/// Python; os padrões são os da R4.D4.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigReconciliacao {
    /// Consultas inconclusivas espaçadas até `INCERTA` virar `EM_CONCILIACAO`.
    pub consultas_inconclusivas: u32,
    /// Distância mínima, em segundos, entre duas consultas inconclusivas para as duas contarem.
    pub intervalo_entre_consultas_s: u32,
    /// `EM_ENVIO` mais novo que isto (segundos) fica para o próximo ciclo.
    pub espera_em_envio_s: u32,
    /// `PREPARADA` mais velha que isto (segundos) é descartada (SPEC-003 R17). Ausente = a
    /// duração de um candle do `timeframe`.
    pub prazo_preparada_s: Option<u32>,
}

impl Default for ConfigReconciliacao {
    fn default() -> Self {
        ConfigReconciliacao {
            consultas_inconclusivas: 3,
            intervalo_entre_consultas_s: 30,
            espera_em_envio_s: 10,
            prazo_preparada_s: None,
        }
    }
}

/// Endereços REST da Binance por ambiente e janela de recepção dos pedidos assinados.
/// Não existe no `config.yaml` da referência (o ccxt escolhia sozinho). Valores do spot da
/// documentação oficial conferida em 30/12/2026: produção `https://api.binance.com`, conta
/// demo `https://demo-api.binance.com`; `recvWindow` padrão 5000 ms, máximo 60000.
/// Futuros USDⓈ-M (R8.D4): produção `https://fapi.binance.com` e demo
/// `https://demo-fapi.binance.com`, **a conferir pelo dono ou pelo revisor** (o dev não abre a
/// documentação da Binance).
/// Qual endereço vale é decidido por `testnet` ([`Config::ambiente`]); nenhum endereço de demo
/// pode ser igual a um de produção.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ConfigBinance {
    pub rest_producao: String,
    pub rest_demo: String,
    pub rest_futuros_producao: String,
    pub rest_futuros_demo: String,
    pub recv_window_ms: u32,
}

impl Default for ConfigBinance {
    fn default() -> Self {
        ConfigBinance {
            rest_producao: "https://api.binance.com".to_owned(),
            rest_demo: "https://demo-api.binance.com".to_owned(),
            rest_futuros_producao: "https://fapi.binance.com".to_owned(),
            rest_futuros_demo: "https://demo-fapi.binance.com".to_owned(),
            recv_window_ms: 5000,
        }
    }
}

/// Maior `recvWindow` aceito pela Binance (ms).
pub const RECV_WINDOW_MAXIMO_MS: u32 = 60_000;

impl ConfigBinance {
    /// Base REST do spot no ambiente.
    pub fn rest(&self, ambiente: Ambiente) -> &str {
        match ambiente {
            Ambiente::Demo => &self.rest_demo,
            Ambiente::Producao => &self.rest_producao,
        }
    }

    /// Base REST de futuros USDⓈ-M no ambiente (R8.D4).
    pub fn rest_futuros(&self, ambiente: Ambiente) -> &str {
        match ambiente {
            Ambiente::Demo => &self.rest_futuros_demo,
            Ambiente::Producao => &self.rest_futuros_producao,
        }
    }

    fn validar(&self) -> Result<(), ErroDominio> {
        for (nome, url) in [
            ("binance.rest_producao", &self.rest_producao),
            ("binance.rest_demo", &self.rest_demo),
            ("binance.rest_futuros_producao", &self.rest_futuros_producao),
            ("binance.rest_futuros_demo", &self.rest_futuros_demo),
        ] {
            let resto = url.strip_prefix("https://").unwrap_or_default();
            let host_ok = !resto.is_empty()
                && resto
                    .trim_end_matches('/')
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
            if !host_ok {
                return Err(erro(format!(
                    "{nome} deve ser https://<host>, sem caminho nem parâmetros"
                )));
            }
        }
        // A trava de ambiente: a demo nunca pode cair num endereço de produção.
        for (nome_demo, demo) in [
            ("binance.rest_demo", &self.rest_demo),
            ("binance.rest_futuros_demo", &self.rest_futuros_demo),
        ] {
            for (nome_prod, prod) in [
                ("binance.rest_producao", &self.rest_producao),
                ("binance.rest_futuros_producao", &self.rest_futuros_producao),
            ] {
                if demo.trim_end_matches('/') == prod.trim_end_matches('/') {
                    return Err(erro(format!(
                        "{nome_demo} não pode ser igual a {nome_prod}"
                    )));
                }
            }
        }
        if !(1..=RECV_WINDOW_MAXIMO_MS).contains(&self.recv_window_ms) {
            return Err(erro(format!(
                "binance.recv_window_ms deve estar entre 1 e {RECV_WINDOW_MAXIMO_MS}"
            )));
        }
        Ok(())
    }
}

/// Configuração completa. Campo ausente = default do `config.yaml` da referência.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub mercado: Mercado,
    pub pares: Pares,
    pub auto_top_n: u32,
    pub moeda_cotacao: String,
    pub timeframe: Timeframe,
    pub estrategia: ConfigEstrategia,
    pub risco: ConfigRisco,
    pub futuros: ConfigFuturos,
    pub custos: ConfigCustos,
    pub backtest: ConfigBacktest,
    pub paper: ConfigPaper,
    /// `true` = conta demo/testnet. Padrão do projeto; não mudar o default.
    pub testnet: bool,
    pub binance: ConfigBinance,
    /// Orçamento por ativo (SPEC-002 P7): o máximo comprometido em entradas, por ativo de
    /// reserva. **Sem padrão**: o valor é decisão do dono. Ativo sem orçamento = nenhuma
    /// entrada que reserve nele (a política recusa).
    #[serde(deserialize_with = "decimal_toml::mapa")]
    pub orcamento: BTreeMap<String, Decimal>,
    pub reconciliacao: ConfigReconciliacao,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            mercado: Mercado::Spot,
            pares: Pares::Auto,
            auto_top_n: 15,
            moeda_cotacao: "USDT".to_owned(),
            timeframe: Timeframe {
                texto: "1h",
                segundos: 3_600,
            },
            estrategia: ConfigEstrategia::default(),
            risco: ConfigRisco::default(),
            futuros: ConfigFuturos::default(),
            custos: ConfigCustos::default(),
            backtest: ConfigBacktest::default(),
            paper: ConfigPaper::default(),
            testnet: true,
            binance: ConfigBinance::default(),
            orcamento: BTreeMap::new(),
            reconciliacao: ConfigReconciliacao::default(),
        }
    }
}

fn erro(msg: impl Into<String>) -> ErroDominio {
    ErroDominio::ConfigInvalida(msg.into())
}

fn pct_entre(nome: &str, v: Decimal, min_exclusivo: bool, max: Decimal) -> Result<(), ErroDominio> {
    let min_ok = if min_exclusivo {
        v > Decimal::ZERO
    } else {
        v >= Decimal::ZERO
    };
    if min_ok && v <= max {
        Ok(())
    } else {
        let abre = if min_exclusivo { "(0" } else { "[0" };
        Err(erro(format!(
            "{nome} deve estar em {abre}, {max}], veio {v}"
        )))
    }
}

/// Limites de `[risco]` (ou `[futuros.risco]`, com o prefixo no nome dos campos).
fn validar_risco(prefixo: &str, r: &ConfigRisco) -> Result<(), ErroDominio> {
    let cem = Decimal::ONE_HUNDRED;
    let nome = |campo: &str| format!("{prefixo}{campo}");
    pct_entre(
        &nome("risco_por_operacao_pct"),
        r.risco_por_operacao_pct,
        true,
        cem,
    )?;
    pct_entre(&nome("stop_loss_pct"), r.stop_loss_pct, true, cem)?;
    if let Some(tp) = r.take_profit_pct
        && tp <= Decimal::ZERO
    {
        return Err(erro(format!(
            "{} deve ser maior que zero (omita o campo para não usar alvo)",
            nome("take_profit_pct")
        )));
    }
    pct_entre(
        &nome("max_alocacao_por_posicao_pct"),
        r.max_alocacao_por_posicao_pct,
        true,
        cem,
    )?;
    pct_entre(
        &nome("perda_diaria_max_pct"),
        r.perda_diaria_max_pct,
        true,
        cem,
    )?;
    if r.max_posicoes_abertas == 0 {
        return Err(erro(format!(
            "{} deve ser pelo menos 1",
            nome("max_posicoes_abertas")
        )));
    }
    Ok(())
}

/// Ativos em maiúsculas ou dígitos e valores ≥ 0.
fn validar_orcamento(secao: &str, m: &BTreeMap<String, Decimal>) -> Result<(), ErroDominio> {
    for (ativo, valor) in m {
        let ok = !ativo.is_empty()
            && ativo
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if !ok {
            return Err(erro(format!("{secao}: ativo inválido {ativo:?}")));
        }
        if *valor < Decimal::ZERO {
            return Err(erro(format!("{secao} de {ativo} negativo: {valor}")));
        }
    }
    Ok(())
}

impl Config {
    /// Lê e valida o texto TOML. Em erro de sintaxe/tipo, a mensagem traz só a linha e o
    /// motivo, nunca o conteúdo da linha.
    pub fn de_toml(texto: &str) -> Result<Self, ErroDominio> {
        let cfg: Config = toml::from_str(texto).map_err(|e| {
            let linha = e
                .span()
                .map(|s| texto[..s.start.min(texto.len())].matches('\n').count() + 1);
            match linha {
                Some(l) => erro(format!("linha {l}: {}", e.message())),
                None => erro(e.message().to_owned()),
            }
        })?;
        cfg.validar()?;
        Ok(cfg)
    }

    /// Validações. As quatro primeiras são as de `robo/config.py`.
    pub fn validar(&self) -> Result<(), ErroDominio> {
        let e = &self.estrategia;
        if e.ema_rapida >= e.ema_lenta {
            return Err(erro("ema_rapida deve ser menor que ema_lenta"));
        }
        if self.risco.stop_loss_pct <= Decimal::ZERO {
            return Err(erro("stop_loss_pct deve ser maior que zero"));
        }
        // No Python só é conferida com mercado = futuros; aqui sempre (o --mercado da CLI pode
        // trocar o mercado depois da leitura).
        if !(1..=125).contains(&self.futuros.alavancagem) {
            return Err(erro("alavancagem inválida (1 a 125)"));
        }
        // (mercado válido: garantido pelo tipo `Mercado` na leitura)

        // --- a mais que o Python ---
        if e.ema_rapida == 0 || e.ema_tendencia == 0 {
            return Err(erro("períodos de EMA devem ser maiores que zero"));
        }
        let cem = Decimal::ONE_HUNDRED;
        validar_risco("", &self.risco)?;
        if let Some(r) = &self.futuros.risco {
            validar_risco("futuros.risco.", r)?;
        }
        let c = &self.custos;
        pct_entre("taxa_spot_pct", c.taxa_spot_pct, false, cem)?;
        pct_entre("taxa_futuros_pct", c.taxa_futuros_pct, false, cem)?;
        pct_entre("slippage_pct", c.slippage_pct, false, cem)?;
        if self.backtest.capital_inicial <= Decimal::ZERO
            || self.paper.capital_inicial <= Decimal::ZERO
        {
            return Err(erro("capital_inicial deve ser maior que zero"));
        }
        if self.paper.intervalo_segundos == 0 {
            return Err(erro("intervalo_segundos deve ser pelo menos 1"));
        }
        if matches!(self.pares, Pares::Auto) && self.auto_top_n == 0 {
            return Err(erro("auto_top_n deve ser pelo menos 1"));
        }
        if let Pares::Lista(l) = &self.pares {
            if l.is_empty() {
                return Err(erro("lista de pares vazia"));
            }
            if let Some(s) = l.iter().find(|s| s.cotacao() != self.moeda_cotacao) {
                return Err(erro(format!(
                    "par {s} não é cotado em {}",
                    self.moeda_cotacao
                )));
            }
        }
        Simbolo::novo("X", &self.moeda_cotacao)
            .map_err(|_| erro(format!("moeda_cotacao inválida: {:?}", self.moeda_cotacao)))?;
        self.binance.validar()?;
        validar_orcamento("orcamento", &self.orcamento)?;
        validar_orcamento("futuros.orcamento", &self.futuros.orcamento)?;
        let r = &self.reconciliacao;
        if r.consultas_inconclusivas == 0
            || r.intervalo_entre_consultas_s == 0
            || r.prazo_preparada_s == Some(0)
        {
            return Err(erro(
                "reconciliacao: consultas_inconclusivas, intervalo_entre_consultas_s e \
                 prazo_preparada_s devem ser maiores que zero",
            ));
        }
        Ok(())
    }

    /// `testnet = true` (o padrão) é a conta demo; só `false` é produção.
    pub fn ambiente(&self) -> Ambiente {
        if self.testnet {
            Ambiente::Demo
        } else {
            Ambiente::Producao
        }
    }

    /// Taxa por lado como fração (ex.: 0,10 % → 0,001), conforme o mercado.
    pub fn taxa(&self) -> Decimal {
        let pct = match self.mercado {
            Mercado::Futuros => self.custos.taxa_futuros_pct,
            Mercado::Spot => self.custos.taxa_spot_pct,
        };
        pct / Decimal::ONE_HUNDRED
    }

    /// Risco e orçamento do mercado configurado, para o modo ao vivo (R8.D1). Futuros exige
    /// `[futuros.risco]` (os parâmetros do spot não valem para futuros) e margem isolada.
    pub fn perfil_ao_vivo(&self) -> Result<Perfil<'_>, ErroDominio> {
        match self.mercado {
            Mercado::Spot => Ok(Perfil {
                mercado: Mercado::Spot,
                risco: &self.risco,
                orcamento: &self.orcamento,
                alavancagem: Decimal::ONE,
            }),
            Mercado::Futuros => {
                let Some(risco) = &self.futuros.risco else {
                    return Err(erro(
                        "futuros ao vivo exige [futuros.risco] com todos os campos: os \
                         parâmetros de risco do spot não valem para futuros",
                    ));
                };
                if self.futuros.modo_margem != ModoMargem::Isolated {
                    return Err(erro(
                        "futuros ao vivo só com margem isolada (futuros.modo_margem = \"isolated\")",
                    ));
                }
                Ok(Perfil {
                    mercado: Mercado::Futuros,
                    risco,
                    orcamento: &self.futuros.orcamento,
                    alavancagem: Decimal::from(self.futuros.alavancagem),
                })
            }
        }
    }

    /// Alavancagem efetiva: a configurada em futuros, 1 no spot.
    pub fn alavancagem(&self) -> Decimal {
        match self.mercado {
            Mercado::Futuros => Decimal::from(self.futuros.alavancagem),
            Mercado::Spot => Decimal::ONE,
        }
    }
}

/// Decimais escritos no TOML como número (`1.0`, `1000`) ou texto (`"0.10"`).
/// Floats viram texto pelo `Display` do f64 (menor texto que volta ao mesmo valor), então
/// `0.1` vira exatamente `0.1`.
mod decimal_toml {
    use std::fmt;
    use std::str::FromStr;

    use rust_decimal::Decimal;
    use serde::Deserializer;
    use serde::de::{self, Visitor};

    struct V;

    impl Visitor<'_> for V {
        type Value = Decimal;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("um número decimal")
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Decimal, E> {
            Ok(Decimal::from(v))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Decimal, E> {
            Ok(Decimal::from(v))
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Decimal, E> {
            if !v.is_finite() {
                return Err(E::custom("número não finito"));
            }
            Decimal::from_str(&v.to_string()).map_err(|_| E::custom("número fora da faixa"))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Decimal, E> {
            Decimal::from_str(v).map_err(|_| E::custom("texto não é um número decimal"))
        }
    }

    pub fn exigido<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        d.deserialize_any(V)
    }

    pub fn opcional<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
        d.deserialize_any(V).map(Some)
    }

    struct Dec(Decimal);

    impl<'de> serde::Deserialize<'de> for Dec {
        fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            d.deserialize_any(V).map(Dec)
        }
    }

    /// Tabela `ativo = número` (ex.: `[orcamento]`).
    pub fn mapa<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<std::collections::BTreeMap<String, Decimal>, D::Error> {
        let m: std::collections::BTreeMap<String, Dec> = serde::Deserialize::deserialize(d)?;
        Ok(m.into_iter().map(|(k, v)| (k, v.0)).collect())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::str::FromStr;

    fn raiz() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn d(s: &str) -> Decimal {
        Decimal::from_str(s).unwrap()
    }

    fn com(trecho: &str) -> Result<Config, ErroDominio> {
        Config::de_toml(trecho)
    }

    #[test]
    fn arquivo_do_projeto_e_igual_aos_defaults() {
        let texto = std::fs::read_to_string(raiz().join("config/autotrade.toml")).unwrap();
        assert_eq!(Config::de_toml(&texto).unwrap(), Config::default());
        assert_eq!(
            Config::de_toml("").unwrap(),
            Config::default(),
            "TOML vazio = defaults"
        );
    }

    /// Lê os escalares do config.yaml da referência (arquivo plano, 2 níveis) sem depender de
    /// biblioteca YAML.
    fn escalares_yaml() -> BTreeMap<String, String> {
        let texto = std::fs::read_to_string(raiz().join("referencia/python/config.yaml")).unwrap();
        let mut secao = String::new();
        let mut m = BTreeMap::new();
        for linha in texto.lines() {
            let sem_comentario = linha.split('#').next().unwrap_or("");
            if sem_comentario.trim().is_empty() {
                continue;
            }
            let recuada = sem_comentario.starts_with(' ');
            let (k, v) = sem_comentario.trim().split_once(':').unwrap();
            let (k, v) = (k.trim(), v.trim());
            if v.is_empty() {
                secao = k.to_owned();
                continue;
            }
            let chave = if recuada {
                format!("{secao}.{k}")
            } else {
                k.to_owned()
            };
            m.insert(chave, v.to_owned());
        }
        m
    }

    #[test]
    fn defaults_iguais_ao_config_yaml_da_referencia() {
        let y = escalares_yaml();
        let c = Config::default();
        let dec = |k: &str, v: Decimal| assert_eq!(d(&y[k]), v, "{k}");
        let txt = |k: &str, v: String| assert_eq!(y[k], v, "{k}");
        txt("mercado", c.mercado.to_string());
        txt("pares", "auto".into());
        assert_eq!(c.pares, Pares::Auto);
        txt("auto_top_n", c.auto_top_n.to_string());
        txt("moeda_cotacao", c.moeda_cotacao.clone());
        txt("timeframe", c.timeframe.to_string());
        txt("estrategia.ema_rapida", c.estrategia.ema_rapida.to_string());
        txt("estrategia.ema_lenta", c.estrategia.ema_lenta.to_string());
        txt(
            "estrategia.filtro_tendencia",
            c.estrategia.filtro_tendencia.to_string(),
        );
        txt(
            "estrategia.ema_tendencia",
            c.estrategia.ema_tendencia.to_string(),
        );
        dec(
            "risco.risco_por_operacao_pct",
            c.risco.risco_por_operacao_pct,
        );
        dec("risco.stop_loss_pct", c.risco.stop_loss_pct);
        txt("risco.take_profit_pct", "null".into());
        assert_eq!(c.risco.take_profit_pct, None);
        dec(
            "risco.max_alocacao_por_posicao_pct",
            c.risco.max_alocacao_por_posicao_pct,
        );
        txt(
            "risco.max_posicoes_abertas",
            c.risco.max_posicoes_abertas.to_string(),
        );
        dec("risco.perda_diaria_max_pct", c.risco.perda_diaria_max_pct);
        txt("futuros.alavancagem", c.futuros.alavancagem.to_string());
        txt("futuros.modo_margem", "isolated".into());
        assert_eq!(c.futuros.modo_margem, ModoMargem::Isolated);
        txt(
            "futuros.stop_na_corretora",
            c.futuros.stop_na_corretora.to_string(),
        );
        dec("custos.taxa_spot_pct", c.custos.taxa_spot_pct);
        dec("custos.taxa_futuros_pct", c.custos.taxa_futuros_pct);
        dec("custos.slippage_pct", c.custos.slippage_pct);
        dec("backtest.capital_inicial", c.backtest.capital_inicial);
        txt("backtest.dias", c.backtest.dias.to_string());
        dec("paper.capital_inicial", c.paper.capital_inicial);
        txt(
            "paper.intervalo_segundos",
            c.paper.intervalo_segundos.to_string(),
        );
        txt("testnet", c.testnet.to_string());
        assert_eq!(
            y.len(),
            26,
            "campo novo no config.yaml sem correspondente aqui"
        );
    }

    // ---- espelho das validações de robo/config.py ----

    #[test]
    fn mercado_invalido() {
        assert!(com("mercado = \"margem\"").is_err());
        assert_eq!(
            com("mercado = \"futuros\"").unwrap().mercado,
            Mercado::Futuros
        );
    }

    #[test]
    fn ema_rapida_deve_ser_menor_que_lenta() {
        let e = com("[estrategia]\nema_rapida = 21\nema_lenta = 21").unwrap_err();
        assert_eq!(
            e,
            ErroDominio::ConfigInvalida("ema_rapida deve ser menor que ema_lenta".into())
        );
        assert!(com("[estrategia]\nema_rapida = 30\nema_lenta = 21").is_err());
        assert!(com("[estrategia]\nema_rapida = 20\nema_lenta = 21").is_ok());
    }

    #[test]
    fn stop_deve_ser_positivo() {
        let e = com("[risco]\nstop_loss_pct = 0").unwrap_err();
        assert_eq!(
            e,
            ErroDominio::ConfigInvalida("stop_loss_pct deve ser maior que zero".into())
        );
        assert!(com("[risco]\nstop_loss_pct = -1.5").is_err());
        assert!(com("[risco]\nstop_loss_pct = 0.5").is_ok());
    }

    #[test]
    fn alavancagem_entre_1_e_125() {
        for v in ["0", "126"] {
            let t = format!("mercado = \"futuros\"\n[futuros]\nalavancagem = {v}");
            assert_eq!(
                com(&t).unwrap_err(),
                ErroDominio::ConfigInvalida("alavancagem inválida (1 a 125)".into())
            );
        }
        for v in ["1", "125"] {
            assert!(
                com(&format!(
                    "mercado = \"futuros\"\n[futuros]\nalavancagem = {v}"
                ))
                .is_ok()
            );
        }
        assert!(
            com("[futuros]\nalavancagem = -2").is_err(),
            "negativo não cabe em u32"
        );
    }

    // ---- validações a mais ----

    #[test]
    fn validacoes_extras() {
        let ruins = [
            "[estrategia]\nema_rapida = 0",
            "[estrategia]\nema_tendencia = 0",
            "[risco]\nrisco_por_operacao_pct = 0",
            "[risco]\nrisco_por_operacao_pct = 101",
            "[risco]\ntake_profit_pct = 0",
            "[risco]\nmax_alocacao_por_posicao_pct = 0",
            "[risco]\nmax_posicoes_abertas = 0",
            "[risco]\nperda_diaria_max_pct = 0",
            "[custos]\nslippage_pct = -0.01",
            "[backtest]\ncapital_inicial = 0",
            "[paper]\nintervalo_segundos = 0",
            "auto_top_n = 0",
            "pares = []",
            "pares = \"todos\"",
            "pares = [\"BTC/BRL\"]",
            "pares = [\"btc/usdt\"]",
            "timeframe = \"1M\"",
            "timeframe = \"7m\"",
            "moeda_cotacao = \"usdt\"",
        ];
        for t in ruins {
            assert!(com(t).is_err(), "deveria rejeitar: {t}");
        }
    }

    #[test]
    fn valores_validos_lidos_como_decimal_exato() {
        let c = com(
            "pares = [\"BTC/USDT\", \"ETH/USDT\"]\ntimeframe = \"15m\"\n\
             [risco]\ntake_profit_pct = 6.0\n[custos]\ntaxa_spot_pct = 0.1\nslippage_pct = \"0.05\"\n\
             [backtest]\ncapital_inicial = 1000",
        )
        .unwrap();
        assert_eq!(
            c.pares,
            Pares::Lista(vec![
                "BTC/USDT".parse().unwrap(),
                "ETH/USDT".parse().unwrap()
            ])
        );
        assert_eq!(c.timeframe.segundos(), 900);
        assert_eq!(c.risco.take_profit_pct, Some(d("6")));
        assert_eq!(
            c.custos.taxa_spot_pct.to_string(),
            "0.1",
            "0.1 do TOML vira exatamente 0.1"
        );
        assert_eq!(c.custos.slippage_pct, d("0.05"));
        assert_eq!(c.backtest.capital_inicial, d("1000"));
        assert_eq!(c.taxa(), d("0.001"));
        assert_eq!(c.alavancagem(), Decimal::ONE);
        let f = com("mercado = \"futuros\"").unwrap();
        assert_eq!(f.taxa(), d("0.0005"));
        assert_eq!(f.alavancagem(), d("2"));
    }

    #[test]
    fn chave_no_toml_e_rejeitada_sem_vazar_o_valor() {
        let segredo = "AbCdEf0123456789SEGREDO";
        for t in [
            format!("api_key = \"{segredo}\""),
            format!("[binance]\napi_secret = \"{segredo}\""),
            format!("testnet = true\nBINANCE_API_SECRET = \"{segredo}\""),
        ] {
            let e = com(&t).unwrap_err().to_string();
            assert!(
                !e.contains(segredo),
                "a mensagem de erro vazou o segredo: {e}"
            );
            assert!(e.contains("linha"), "{e}");
        }
    }

    #[test]
    fn campo_desconhecido_em_secao_e_rejeitado() {
        assert!(com("[risco]\nstop = 3").is_err());
    }

    #[test]
    fn binance_padrao_e_demo() {
        let c = Config::default();
        assert_eq!(c.ambiente(), Ambiente::Demo);
        assert_eq!(c.binance.rest(c.ambiente()), "https://demo-api.binance.com");
        assert_eq!(
            c.binance.rest(Ambiente::Producao),
            "https://api.binance.com"
        );
        assert_eq!(c.binance.recv_window_ms, 5000);
        let real = com("testnet = false").unwrap();
        assert_eq!(real.ambiente(), Ambiente::Producao);
        assert_eq!(
            real.binance.rest(real.ambiente()),
            "https://api.binance.com"
        );
    }

    #[test]
    fn binance_aceita_outros_hosts_https() {
        let c = com(
            "[binance]\nrest_demo = \"https://testnet.binance.vision/\"\nrecv_window_ms = 60000",
        )
        .unwrap();
        assert_eq!(
            c.binance.rest(Ambiente::Demo),
            "https://testnet.binance.vision/"
        );
        assert_eq!(c.binance.rest_producao, "https://api.binance.com");
        assert!(com("[binance]\nrest_producao = \"https://api-gcp.binance.com:443\"").is_ok());
    }

    #[test]
    fn binance_futuros_tem_endereco_proprio_por_ambiente() {
        let c = Config::default();
        assert_eq!(
            c.binance.rest_futuros(Ambiente::Demo),
            "https://demo-fapi.binance.com"
        );
        assert_eq!(
            c.binance.rest_futuros(Ambiente::Producao),
            "https://fapi.binance.com"
        );
        let c = com("[binance]\nrest_futuros_demo = \"https://futuros.exemplo/\"").unwrap();
        assert_eq!(
            c.binance.rest_futuros(Ambiente::Demo),
            "https://futuros.exemplo/"
        );
        assert_eq!(
            c.binance.rest(Ambiente::Demo),
            "https://demo-api.binance.com"
        );
    }

    #[test]
    fn binance_recusa_endereco_ou_janela_invalidos() {
        for t in [
            "rest_demo = \"http://demo-api.binance.com\"",
            "rest_demo = \"demo-api.binance.com\"",
            "rest_demo = \"https://\"",
            "rest_demo = \"https://demo-api.binance.com/api\"",
            "rest_demo = \"https://demo-api.binance.com?x=1\"",
            "rest_producao = \"https://api.binance.com/\"\nrest_demo = \"https://api.binance.com\"",
            "rest_futuros_demo = \"http://demo-fapi.binance.com\"",
            "rest_futuros_producao = \"https://fapi.binance.com/fapi\"",
            "rest_futuros_demo = \"https://fapi.binance.com/\"",
            "rest_futuros_demo = \"https://api.binance.com\"",
            "rest_demo = \"https://fapi.binance.com\"",
            "recv_window_ms = 0",
            "recv_window_ms = 60001",
        ] {
            let e = com(&format!("[binance]\n{t}")).unwrap_err();
            assert!(e.to_string().contains("binance."), "{t}: {e}");
        }
        assert!(com("[binance]\nrecv_window_ms = 1").is_ok());
    }

    #[test]
    fn orcamento_sem_padrao_e_conferido() {
        assert!(
            Config::default().orcamento.is_empty(),
            "sem valor inventado"
        );
        let c = com("[orcamento]\nUSDT = 200\nBTC = 0.01\nETH = \"0.5\"").unwrap();
        let esperado: BTreeMap<String, Decimal> = [
            ("USDT".to_owned(), d("200")),
            ("BTC".to_owned(), d("0.01")),
            ("ETH".to_owned(), d("0.5")),
        ]
        .into_iter()
        .collect();
        assert_eq!(c.orcamento, esperado);
        assert!(
            com("[orcamento]\nUSDT = 0").is_ok(),
            "zero = nada a comprometer"
        );
        for t in [
            "[orcamento]\nUSDT = -1",
            "[orcamento]\nusdt = 1",
            "[orcamento]\n\"\" = 1",
            "[orcamento]\n\"US-DT\" = 1",
        ] {
            let e = com(t).unwrap_err();
            assert!(e.to_string().contains("orcamento"), "{t}: {e}");
        }
        assert!(com("[orcamento]\nUSDT = \"x\"").is_err());
    }

    #[test]
    fn reconciliacao_tem_padroes_e_recusa_zero() {
        let r = Config::default().reconciliacao;
        assert_eq!(
            (
                r.consultas_inconclusivas,
                r.intervalo_entre_consultas_s,
                r.espera_em_envio_s,
                r.prazo_preparada_s
            ),
            (3, 30, 10, None)
        );
        let c = com("[reconciliacao]\nespera_em_envio_s = 0\nprazo_preparada_s = 600").unwrap();
        assert_eq!(c.reconciliacao.espera_em_envio_s, 0);
        assert_eq!(c.reconciliacao.prazo_preparada_s, Some(600));
        for t in [
            "[reconciliacao]\nconsultas_inconclusivas = 0",
            "[reconciliacao]\nintervalo_entre_consultas_s = 0",
            "[reconciliacao]\nprazo_preparada_s = 0",
        ] {
            let e = com(t).unwrap_err();
            assert!(e.to_string().contains("reconciliacao"), "{t}: {e}");
        }
        assert!(com("[reconciliacao]\nxyz = 1").is_err());
    }

    const RISCO_FUTUROS: &str = "[futuros.risco]
risco_por_operacao_pct = 0.5
stop_loss_pct = 1.5
max_alocacao_por_posicao_pct = 10
max_posicoes_abertas = 2
perda_diaria_max_pct = 3
";

    #[test]
    fn perfil_do_spot_e_o_risco_e_o_orcamento_de_sempre() {
        let c = com("[orcamento]\nUSDT = 100\n").unwrap();
        let p = c.perfil_ao_vivo().unwrap();
        assert_eq!(p.mercado, Mercado::Spot);
        assert_eq!(p.risco, &c.risco);
        assert_eq!(p.orcamento.get("USDT"), Some(&Decimal::from(100)));
        assert_eq!(p.alavancagem, Decimal::ONE);
        // [futuros.risco] não muda o spot
        let c = com(&format!("{RISCO_FUTUROS}[orcamento]\nUSDT = 100\n")).unwrap();
        assert_eq!(c.perfil_ao_vivo().unwrap().risco, &ConfigRisco::default());
    }

    #[test]
    fn futuros_ao_vivo_exige_o_proprio_perfil_e_nao_herda_o_do_spot() {
        // sem [futuros.risco]: recusado, mesmo com [risco] e [orcamento] do spot
        let c = com("mercado = \"futuros\"\n[risco]\nstop_loss_pct = 2\n[orcamento]\nUSDT = 100\n")
            .unwrap();
        let e = c.perfil_ao_vivo().unwrap_err().to_string();
        assert!(e.contains("[futuros.risco]"), "{e}");

        let c = com(&format!(
            "mercado = \"futuros\"\n[risco]\nstop_loss_pct = 2\n[orcamento]\nUSDT = 100\n\
             [futuros]\nalavancagem = 3\n{RISCO_FUTUROS}[futuros.orcamento]\nUSDT = 40\n"
        ))
        .unwrap();
        let p = c.perfil_ao_vivo().unwrap();
        assert_eq!(p.mercado, Mercado::Futuros);
        assert_eq!(
            p.risco.stop_loss_pct,
            Decimal::new(15, 1),
            "não o 2 do spot"
        );
        assert_eq!(p.risco.risco_por_operacao_pct, Decimal::new(5, 1));
        assert_eq!(p.risco.max_posicoes_abertas, 2);
        assert_eq!(p.risco.take_profit_pct, None);
        assert_eq!(p.orcamento.get("USDT"), Some(&Decimal::from(40)));
        assert_eq!(p.orcamento.len(), 1);
        assert_eq!(p.alavancagem, Decimal::from(3));

        // sem [futuros.orcamento]: vazio (o do spot não vale)
        let c = com(&format!(
            "mercado = \"futuros\"\n[orcamento]\nUSDT = 100\n{RISCO_FUTUROS}"
        ))
        .unwrap();
        assert!(c.perfil_ao_vivo().unwrap().orcamento.is_empty());
    }

    #[test]
    fn perfil_de_futuros_tem_todos_os_campos_e_os_mesmos_limites() {
        // cada campo exigido faz falta (nada vem do default)
        for campo in [
            "risco_por_operacao_pct",
            "stop_loss_pct",
            "max_alocacao_por_posicao_pct",
            "max_posicoes_abertas",
            "perda_diaria_max_pct",
        ] {
            let sem: String = RISCO_FUTUROS
                .lines()
                .filter(|l| !l.starts_with(campo))
                .map(|l| format!("{l}\n"))
                .collect();
            let e = com(&sem).unwrap_err().to_string();
            assert!(
                e.contains("missing field") && e.contains(campo),
                "{campo}: {e}"
            );
        }
        let alvo = com(&format!("{RISCO_FUTUROS}take_profit_pct = 4\n")).unwrap();
        assert_eq!(
            alvo.futuros.risco.unwrap().take_profit_pct,
            Some(Decimal::from(4))
        );
        assert!(com(&format!("{RISCO_FUTUROS}xyz = 1\n")).is_err());
        for (velho, novo, campo) in [
            ("stop_loss_pct = 1.5", "stop_loss_pct = 0", "stop_loss_pct"),
            (
                "stop_loss_pct = 1.5",
                "stop_loss_pct = 101",
                "stop_loss_pct",
            ),
            (
                "risco_por_operacao_pct = 0.5",
                "risco_por_operacao_pct = 0",
                "risco_por_operacao_pct",
            ),
            (
                "max_alocacao_por_posicao_pct = 10",
                "max_alocacao_por_posicao_pct = 0",
                "max_alocacao_por_posicao_pct",
            ),
            (
                "max_posicoes_abertas = 2",
                "max_posicoes_abertas = 0",
                "max_posicoes_abertas",
            ),
            (
                "perda_diaria_max_pct = 3",
                "perda_diaria_max_pct = 0",
                "perda_diaria_max_pct",
            ),
        ] {
            let e = com(&RISCO_FUTUROS.replace(velho, novo))
                .unwrap_err()
                .to_string();
            assert!(e.contains(&format!("futuros.risco.{campo}")), "{novo}: {e}");
        }
        let e = com(&format!("{RISCO_FUTUROS}take_profit_pct = 0\n"))
            .unwrap_err()
            .to_string();
        assert!(e.contains("futuros.risco.take_profit_pct"), "{e}");
        for o in ["usdt = 1", "USDT = -1"] {
            let e = com(&format!("[futuros.orcamento]\n{o}\n"))
                .unwrap_err()
                .to_string();
            assert!(e.contains("futuros.orcamento"), "{o}: {e}");
        }
    }

    #[test]
    fn futuros_ao_vivo_so_com_margem_isolada() {
        let c = com(&format!(
            "mercado = \"futuros\"\n[futuros]\nmodo_margem = \"cross\"\n{RISCO_FUTUROS}"
        ))
        .unwrap();
        let e = c.perfil_ao_vivo().unwrap_err().to_string();
        assert!(e.contains("isolada"), "{e}");
        // o backtest de futuros com cross continua lendo (paridade com o Python)
        assert_eq!(c.futuros.modo_margem, ModoMargem::Cross);
    }
}
