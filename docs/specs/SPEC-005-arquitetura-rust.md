# SPEC-005 — Arquitetura da implementação em Rust

- Estado: proposta aprovada pelo dono (reescrita em Rust, 29/12/2026) · ADR: [0003](../decisions/0003-reescrita-em-rust.md)
- Comportamento: SPEC-001 (estratégia), SPEC-002 (risco), SPEC-003 (ordens), SPEC-004 (contratos).
- Referência executável: `referencia/python/` + arquivos de paridade em `testdata/paridade/`.

## Estrutura do repositório (alvo)

```
Cargo.toml                 workspace
rust-toolchain.toml        stable + rustfmt + clippy
config/autotrade.toml      configuração (sem chaves)
crates/
  dominio/                 autotrade-dominio      tipos, estados e transições, config (sem I/O), credenciais
  indicadores/             autotrade-indicadores  EMA, SMA (lote e incremental)
  estrategia/              autotrade-estrategia   trait Estrategia, EmaCross
  risco/                   autotrade-risco        tamanho, stop, limites, reserva
  backtest/                autotrade-backtest     simulador e métricas
  exchange/                autotrade-exchange     trait Exchange + ExchangeFalsa
  binance/                 autotrade-binance      REST spot/futuros, assinatura, filtros
  armazenamento/           autotrade-armazenamento SQLite: intenções, ordens, fills, reservas, ledger
  motor/                   autotrade-motor        laço ao vivo, emissor, reconciliador, paper
  cli/                     autotrade (bin)        backtest | paper | real
testdata/paridade/         saídas da referência Python
referencia/python/         robô Python original (congelado)
```

## Dependências entre crates

```mermaid
flowchart TB
    CLI[cli · autotrade] --> MOT[motor]
    CLI --> BCK[backtest]
    MOT --> EST[estrategia]
    MOT --> RIS[risco]
    MOT --> ARM[armazenamento]
    MOT --> EXC[exchange]
    BIN[binance] --> EXC
    CLI --> BIN
    BCK --> EST
    BCK --> RIS
    EST --> IND[indicadores]
    RIS --> DOM[dominio]
    ARM --> DOM
    EXC --> DOM
    EST --> DOM
    IND --> DOM
```

Regra: só `binance` conhece HTTP; só `motor` (emissor) chama `Exchange::criar_ordem`;
`estrategia` e `indicadores` não dependem de I/O.

## Contratos principais (esboço)

```rust
pub trait Estrategia {
    /// Recebe só candles FECHADOS; devolve um sinal por candle, sem olhar candles futuros.
    /// Candle com `fechado == false` é recusado com `ErroEstrategia::CandleAberto { indice }`.
    fn sinais(&self, candles: &[Candle]) -> Result<Vec<SaidaSinal>, ErroEstrategia>; // sinal, permite_long, permite_short
}

pub trait Exchange {          // crate autotrade-exchange (R4.D1); Fill vem do domínio
    fn criar_ordem(&self, pedido: &PedidoOrdem) -> Result<RespostaOrdem, ErroEnvio>;
    fn consultar_ordem_por_client_id(&self, simbolo: &Simbolo, id: &ClientOrderId) -> Result<Option<OrdemRemota>, ErroConsulta>;
    fn ordens_abertas(&self, simbolo: &Simbolo) -> Result<Vec<OrdemRemota>, ErroConsulta>;
    fn negocios(&self, simbolo: &Simbolo, desde: &Cursor) -> Result<Vec<Fill>, ErroConsulta>;
    fn saldos(&self) -> Result<Vec<Saldo>, ErroConsulta>;
    fn cancelar_ordem(&self, simbolo: &Simbolo, id: &ClientOrderId) -> Result<RespostaCancelamento, ErroEnvio>;
    fn candles(&self, simbolo: &Simbolo, timeframe: Timeframe, limite: usize) -> Result<Vec<Candle>, ErroConsulta>;
    fn regras_simbolo(&self, simbolo: &Simbolo) -> Result<RegrasSimbolo, ErroConsulta>;
}
// Cursor { Inicio, AposNegocio(id_negocio) }
// ErroConsulta { Indisponivel, LimiteTaxa, CursorInvalido, SimboloDesconhecido } — consulta que
// falha é inconclusiva, nunca "não existe".

pub enum ErroEnvio {
    Rejeitada { codigo: i64, motivo: String }, // definitivo → REJEITADA
    ResultadoDesconhecido(String),             // timeout, -1007, 5xx → INCERTA
    LimiteTaxa { tentar_apos: Duration },      // 429/418 → nada enviado; não reenvia sozinho
}
```

A interface é síncrona no domínio; o adaptador Binance pode usar `tokio` + `reqwest` por dentro.

## Escolhas técnicas

| Tema | Escolha | Motivo |
|---|---|---|
| Decimais | `rust_decimal` | Dinheiro e quantidade exatos (guia, seção 3) |
| Banco | SQLite via `rusqlite` (bundled), WAL | Transações locais sem servidor; PostgreSQL só com vários processos |
| HTTP | `reqwest` (rustls) + `tokio` | Padrão do ecossistema |
| Assinatura | `hmac` + `sha2` | HMAC-SHA256 da Binance |
| CLI | `clap` (derive) | — |
| Config | `serde` + `toml` | Nativo do Rust; o `config.yaml` fica só na referência |
| Erros | `thiserror` nas libs, `anyhow` só no binário | — |
| Logs | `tracing` | Sem cabeçalhos, assinaturas ou chaves |
| Testes | `cargo test`, `wiremock`, `proptest` | Sem rede; propriedades para indicadores e reservas |

Versões estáveis em 29/12/2026 (crates.io): rust 1.101, rust_decimal 1.43, rusqlite 0.44,
tokio 1.55, reqwest 0.13, clap 4.6, serde 1.0, toml 1.2, thiserror 2.0, anyhow 1.0, hmac 0.13,
sha2 0.11, chrono 0.4, tracing 0.1, csv 1.4, wiremock 0.6, proptest 1.12. Fixar no
`[workspace.dependencies]` e conferir de novo ao instalar.

## Paridade com a referência

| O quê | Critério |
|---|---|
| EMA | erro absoluto < 1e-9 |
| Sinais EMA Cross (com e sem filtro) | idênticos |
| Operações do backtest (ts, lado, motivo) | idênticas |
| Métricas do backtest | diferença < 0,01 p.p. |
| Tamanho de posição, stop, alvo | iguais em Decimal arredondado a 8 casas |

Diferenças intencionais (ex.: o Rust usa Decimal no backtest) DEVEM ser listadas na entrega.
