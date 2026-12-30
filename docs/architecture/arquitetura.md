# Arquitetura

> As seções 1 a 3 descrevem a **referência Python** (`referencia/python/` após a R0). A
> implementação nova em Rust está na [SPEC-005](../specs/SPEC-005-arquitetura-rust.md); a seção 4
> (arquitetura-alvo) vale para ela.

## 1. Visão de componentes (como está hoje)

```mermaid
flowchart TB
    subgraph CLI["main.py (linha de comando)"]
        BT[cmd_backtest]
        PP[cmd_paper]
        RL[cmd_real<br/>travas: testnet, flag, OPERAR]
    end

    subgraph NUCLEO["robo/"]
        CFG[config.py<br/>carregar_config · carregar_credenciais<br/>taxa · alavancagem]
        DAD[dados.py<br/>criar_exchange · selecionar_pares<br/>baixar_historico · ultimos_candles<br/>remover_candle_aberto · carregar_csv]
        IND[indicadores.py<br/>ema]
        EST[estrategia.py<br/>calcular_sinais · candles_minimos]
        RIS[risco.py<br/>tamanho_posicao · precos_saida]
        BCK[backtest.py<br/>rodar_backtest · tabela]
        ROB[robo.py<br/>Robo.ciclo · Robo.rodar]
        COR[corretoras.py<br/>Corretora · CorretoraPaper · CorretoraReal]
    end

    subgraph EXT["Externo"]
        BIN[(Binance API<br/>spot / USDⓈ-M / demo)]
        ENV[/.env<br/>chaves/]
        YML[/config.yaml/]
    end

    subgraph ARQ["Arquivos gerados"]
        STA[(estado/modo_mercado.json)]
        LOG[(logs/operacoes_modo.csv<br/>logs/robo.log<br/>logs/backtest_resultado.csv)]
        CCH[(dados/*.csv cache)]
    end

    YML --> CFG
    ENV --> CFG
    BT --> DAD --> BCK
    BCK --> EST --> IND
    BCK --> RIS
    PP --> ROB
    RL --> ROB
    ROB --> DAD
    ROB --> EST
    ROB --> RIS
    ROB --> COR
    DAD <--> BIN
    COR -->|só CorretoraReal| BIN
    COR --> STA
    COR --> LOG
    DAD --> CCH
```

### Responsabilidades

| Módulo | Faz | Não faz |
|---|---|---|
| `config.py` | Lê e valida `config.yaml`; lê chaves só do `.env` | Não guarda chaves em memória além do necessário |
| `dados.py` | Cria o cliente ccxt (spot `binance`, futuros `binanceusdm`, demo), escolhe pares, baixa candles e descarta o candle aberto | Não envia ordens |
| `indicadores.py` | EMA (`ewm(span, adjust=False, min_periods=período)`) | — |
| `estrategia.py` | Gera `sinal`, `permite_long`, `permite_short` | Não decide tamanho nem envia ordem |
| `risco.py` | Quantidade pelo risco e teto; preços de stop e alvo | Não conhece saldo real |
| `backtest.py` | Simula candle a candle, mesmas regras do ao vivo | Não aplica limites de carteira (posições máx., perda diária) |
| `robo.py` | Laço: stops, limite diário, sinais, entradas | Não fala direto com a API de ordens |
| `corretoras.py` | Executa (simulado ou real), persiste posições e registra CSV | Não reconcilia com a exchange (lacuna do Marco A) |

## 2. Sequência de um ciclo ao vivo

```mermaid
sequenceDiagram
    autonumber
    participant L as Robo.rodar
    participant C as Robo.ciclo
    participant X as Binance (ccxt)
    participant E as estrategia
    participant K as risco
    participant B as Corretora
    participant S as estado/*.json

    L->>C: a cada intervalo_segundos
    C->>B: posicoes()
    B->>S: lê
    C->>X: fetch_tickers(pares)
    loop cada posição aberta
        C->>C: preço <= stop (long) ou >= stop (short)?
        C->>B: fechar(simbolo, preço, "stop"/"alvo")
    end
    C->>B: capital(preços)
    C->>C: limite de perda diária atingido?
    loop cada par
        C->>X: fetch_ohlcv (candles_minimos + 1)
        C->>C: remove candle aberto; já processado?
        C->>S: grava ultimo_candle[par]
        C->>E: calcular_sinais(df).iloc[-1]
        alt sinal contrário à posição
            C->>B: fechar(..., "cruzamento")
        end
        alt sinal de entrada permitido e sem bloqueio
            C->>K: tamanho_posicao, precos_saida
            C->>B: abrir(simbolo, lado, qtd, preço, stop, alvo)
            B->>X: create_order market (só real/demo)
            B->>S: grava posição
            opt futuros e stop_na_corretora
                B->>X: STOP_MARKET reduceOnly
            end
        end
    end
```

Observação importante: o `ultimo_candle` é gravado **antes** da ordem. Se a chamada de ordem
falhar por rede, o mesmo candle não gera um segundo envio, mas a posição pode ficar sem registro
local caso a Binance tenha aceitado a ordem. É a lacuna tratada na
[SPEC-003](../specs/SPEC-003-ciclo-de-ordens.md).

## 3. Estados de uma posição (hoje)

```mermaid
stateDiagram-v2
    [*] --> SemPosicao
    SemPosicao --> Comprada: cruzamento de alta<br/>(permite_long)
    SemPosicao --> Vendida: cruzamento de baixa<br/>(só futuros, permite_short)
    Comprada --> SemPosicao: cruzamento de baixa / stop / alvo
    Vendida --> SemPosicao: cruzamento de alta / stop / alvo
    Vendida --> SemPosicao: stop executado na corretora<br/>(detectado em fechar)
```

Em futuros, o cruzamento contrário fecha a posição e, no mesmo ciclo, pode abrir a oposta
("virar a mão"), se as regras de risco permitirem.

## 4. Arquitetura-alvo (guia Lidera, seção 3)

```mermaid
flowchart LR
    AM[Adaptador de mercado] --> EV[Eventos normalizados<br/>MarketEvent]
    EV --> SI[Indicadores e sinais<br/>Signal / ModelOutput]
    SI --> PD[Política de decisão<br/>Intent]
    PD --> RR[Risco e reserva<br/>RiskDecision]
    RR --> EM[Emissor autorizado]
    EM --> EX[(Exchange)]
    EX -->|eventos privados e consultas| RC[Reconciliador]
    RC --> LV[(Livro contábil<br/>JournalEntry · Fill)]
    RC --> RR
    PN[Painel] -->|consulta projeções| LV
    PN -->|comandos auditados| RR
```

Mapeamento do código atual para o alvo:

| Alvo | Hoje | Lacuna |
|---|---|---|
| Adaptador de mercado | `dados.py` | Sem `MarketEvent`, sem `received_at`/`available_at`, sem detecção de lacuna |
| Indicadores e sinais | `indicadores.py`, `estrategia.py` | Sem id/versão/validade do sinal |
| Política de decisão | `Robo.ciclo` | Intenção não é persistida antes do envio |
| Risco e reserva | `risco.py` + checagens em `Robo.ciclo` | Sem reserva transacional nem orçamento compartilhado |
| Emissor | `CorretoraReal.abrir/fechar` | Sem `clientOrderId` estável, sem estado `EM_ENVIO`/`INCERTA` |
| Reconciliador e ledger | — | Inexistente; floats em vez de decimais exatos |

O plano de evolução está no [roadmap](../roteiros/roadmap.md).
