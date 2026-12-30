# Lidera Auto Trade

Robô que opera automaticamente na **Binance** guiado por indicadores técnicos, começando pela
estratégia **EMA Cross** no **spot** e em **futuros USDⓈ-M**, com modos **backtest**, **paper** e
**real** (conta demo por padrão).

> ⚠️ Trading envolve risco de perda total. Resultados passados não garantem resultados futuros.
> O projeto está em **desenvolvimento**: não há aptidão declarada para dinheiro real.

## Situação (30/12/2026)

**O robô novo é escrito em Rust** e está sendo construído por etapas (frentes R0 a R9,
[ADR 0003](docs/decisions/0003-reescrita-em-rust.md)). Ele ainda **não opera**: por enquanto tem a base,
o domínio, os indicadores e a estratégia, todos testados contra a versão antiga.

O código **Python** em `referencia/python/` é a **versão antiga**, congelada. Ela não recebe mais
funções; serve só como referência para conferir que o Rust calcula exatamente igual
(arquivos em `testdata/paridade/`).

| Etapa (Rust) | Estado |
|---|---|
| R0: workspace Cargo e arquivos de paridade | ✅ pronto |
| R1: domínio (mercado, candle, ordem, configuração, credenciais) | ✅ pronto |
| R2: indicadores EMA/SMA e estratégia EMA Cross, idênticos ao Python | ✅ pronto |
| R3: backtest e comando `autotrade backtest` | ✅ pronto |
| R4: ordens com recuperação (envio único, reconciliação, bloqueio por símbolo) | ✅ pronto (só com corretora falsa) |
| R5: risco e reserva (orçamento, máximo de posições, perda diária) | ✅ pronto (só com corretora falsa) |
| R6: ligação com a Binance Spot (dados, ordens assinadas, regras dos pares) | ✅ pronto (testado só com servidor falso) |
| R7: motor ao vivo, `paper` e `real` na demo (Marco A) | ⏳ |
| R8: futuros USDⓈ-M · R9: fechamento | ⏳ |
| W0–W6: Web3 (leitura, corretoras descentralizadas, transferências) | 📝 proposta, depois da R7 |

Até a R7, quem quiser rodar backtest ou paper usa a referência Python (seção Uso).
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

### Referência Python (versão antiga, congelada; usar só até a R7)

```powershell
cd D:\Sites\AUTOTRADE\referencia\python      # antes da R0: na raiz do projeto
..\..\.venv\Scripts\activate
python -m pytest
python main.py backtest
python main.py paper
```

Não use o modo real do Python: ele tem a lacuna descrita na
[SPEC-003](docs/specs/SPEC-003-ciclo-de-ordens.md) (ordem aceita pela Binance pode ficar sem registro).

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

Arquitetura Rust: [SPEC-005](docs/specs/SPEC-005-arquitetura-rust.md). Comportamento: SPEC-001 a 004.
Fluxogramas: [docs/architecture/fluxogramas.md](docs/architecture/fluxogramas.md).

## Estrutura

```
Cargo.toml, crates/       implementação Rust (criada na R0)
config/autotrade.toml     configuração (R1)
testdata/paridade/        saídas da referência Python que o Rust reproduz
referencia/python/        robô Python original (movido na R0)
docs/                     documentação: architecture, decisions, specs (SPEC-001 a 006), runbooks,
                          roteiros, security, privacy, evidence, research, inputs, ux e frentes
ferramentas/              instalador de agents, skills e settings do Claude Code
.claude/                  skills lidera-trade-* e (após instalar) agents do projeto
CLAUDE.md                 regras para o Claude Code
```

## Documentação

| Documento | Conteúdo |
|---|---|
| [docs/README.md](docs/README.md) | Índice geral |
| [docs/frentes/](docs/frentes/) | Plano em frentes e deltas, entregas e revisões |
| [docs/architecture/arquitetura.md](docs/architecture/arquitetura.md) | Arquitetura em Rust e a referência Python |
| [docs/architecture/fluxogramas.md](docs/architecture/fluxogramas.md) | Ciclo ao vivo, entrada, backtest, recuperação de ordem |
| [docs/architecture/estrategia-ema-cross.md](docs/architecture/estrategia-ema-cross.md) · [docs/architecture/risco.md](docs/architecture/risco.md) | Regras de estratégia e risco |
| [docs/runbooks/operacao.md](docs/runbooks/operacao.md) | Como rodar, chaves, incidentes |
| [docs/roteiros/roadmap.md](docs/roteiros/roadmap.md) | Marcos A–D |
| [docs/decisions/](docs/decisions/) | Decisões de arquitetura |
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
