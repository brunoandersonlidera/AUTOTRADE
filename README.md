# Lidera Auto Trade

Robô que opera automaticamente na **Binance** guiado por indicadores técnicos, começando pela
estratégia **EMA Cross** no **spot** e em **futuros USDⓈ-M**, com modos **backtest**, **paper** e
**real** (conta demo por padrão).

> ⚠️ Trading envolve risco de perda total. Resultados passados não garantem resultados futuros.
> O projeto está em **desenvolvimento**: não há aptidão declarada para dinheiro real.

## Situação (29/12/2026)

O dono decidiu **reescrever o robô em Rust** ([ADR 0003](docs/adr/0003-reescrita-em-rust.md)).
O robô Python que já funciona vira **referência** em `referencia/python/` e gera os arquivos de
paridade que o Rust precisa reproduzir.

| Etapa | Estado |
|---|---|
| Robô Python (EMA Cross, backtest, paper, real com travas) | ✅ referência, congelado |
| R0–R3: workspace Rust, domínio, EMA Cross e backtest com paridade | ⏳ em andamento |
| R4–R7: ordens com recuperação, reserva, Binance Spot, motor ao vivo (Marco A) | ⏳ |
| R8: futuros USDⓈ-M | ⏳ |

Status ao vivo: [docs/frentes/STATUS.md](docs/frentes/STATUS.md).

## Repositório

GitHub: https://github.com/brunoandersonlidera/AUTOTRADE (branch `main`). O histórico começa no
commit da linha de base do robô Python. Segredos nunca vão para o repositório: `.env`, `estado/`,
`logs/`, `dados/`, `.venv/` e `target/` estão no `.gitignore`.

## Uso

### Rust (à medida que as frentes forem entregues)

```powershell
cd D:\Sites\AUTOTRADE
cargo test --workspace
cargo run -p autotrade -- backtest --csv testdata/paridade/candles.csv      # a partir da R3
cargo run -p autotrade -- paper                                             # a partir da R7
```

### Referência Python (funciona hoje)

```powershell
cd D:\Sites\AUTOTRADE\referencia\python      # antes da R0: na raiz do projeto
..\..\.venv\Scripts\activate
python -m pytest
python main.py backtest
python main.py paper
```

Não use o modo real do Python: ele tem a lacuna descrita na
[SPEC-003](specs/SPEC-003-ciclo-de-ordens.md) (ordem aceita pela Binance pode ficar sem registro).

## Como funciona

```mermaid
flowchart LR
    B[(Binance)] -->|candles fechados| E[estrategia<br/>EMA Cross]
    E -->|sinal| M[motor]
    M --> R[risco<br/>tamanho, stop, reserva]
    R --> EM[emissor<br/>intenção durável]
    EM -->|ordem com clientOrderId| B
    B -->|ordens, negócios| RC[reconciliador]
    RC --> DB[(SQLite<br/>intenções, fills, ledger)]
    EM --> DB
```

Arquitetura Rust: [SPEC-005](specs/SPEC-005-arquitetura-rust.md). Comportamento: SPEC-001 a 004.
Fluxogramas: [docs/fluxogramas.md](docs/fluxogramas.md).

## Estrutura

```
Cargo.toml, crates/       implementação Rust (criada na R0)
config/autotrade.toml     configuração (R1)
testdata/paridade/        saídas da referência Python que o Rust reproduz
referencia/python/        robô Python original (movido na R0)
docs/                     documentação, diagramas, ADRs, roteiro e frentes de trabalho
specs/                    especificações SPEC-001 a SPEC-005
ferramentas/              instalador de agents, skills e settings do Claude Code
.claude/                  skills lidera-trade-* e (após instalar) agents do projeto
CLAUDE.md                 regras para o Claude Code
```

## Documentação

| Documento | Conteúdo |
|---|---|
| [docs/README.md](docs/README.md) | Índice geral |
| [docs/frentes/](docs/frentes/) | Plano em frentes e deltas, entregas e revisões |
| [docs/arquitetura.md](docs/arquitetura.md) | Arquitetura atual (Python) e alvo |
| [docs/fluxogramas.md](docs/fluxogramas.md) | Ciclo ao vivo, entrada, backtest, recuperação de ordem |
| [docs/estrategia-ema-cross.md](docs/estrategia-ema-cross.md) · [docs/risco.md](docs/risco.md) | Regras de estratégia e risco |
| [docs/operacao.md](docs/operacao.md) | Como rodar, chaves, incidentes |
| [docs/roadmap.md](docs/roadmap.md) | Marcos A–D |
| [docs/adr/](docs/adr/) | Decisões de arquitetura |
| [docs/lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md](docs/lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md) | Guia de engenharia |

## Claude Code

Papéis: o Claude no VS Code é o **dev**; o Claude do projeto é **revisor e tester**. Eles se
coordenam pelos arquivos em `docs/frentes/`.

Instalar ou atualizar os agents e skills do projeto em `.claude/`:

```powershell
py -3 ferramentas\instalar_claude.py --aplicar --atualizar
```

Agents: `revisor-risco`, `engenheiro-binance`, `analista-backtest`, `auditor-seguranca`.
Skills: `/robo-nova-estrategia`, `/robo-rodar-backtest` e o pacote `/lidera-trade-*`.
