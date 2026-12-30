# Fluxogramas

## 1. Escolha do modo (main.py)

```mermaid
flowchart TD
    A([python main.py comando]) --> B[Carrega e valida config.yaml]
    B --> C{Sobrescritas?<br/>--mercado --pares --timeframe}
    C --> D{comando}
    D -->|backtest| BT[Fluxo 4: backtest]
    D -->|paper| PA[Exchange só com dados públicos<br/>+ CorretoraPaper]
    D -->|real| R1{testnet: true?}
    R1 -->|sim| R4[Modo DEMO<br/>demo.binance.com]
    R1 -->|não| R2{--confirmo-dinheiro-real?}
    R2 -->|não| X1([Sai: bloqueado])
    R2 -->|sim| R3{Digitou OPERAR?}
    R3 -->|não| X2([Sai: cancelado])
    R3 -->|sim| R5[Modo REAL]
    R4 --> K{Chaves no .env?}
    R5 --> K
    K -->|não| X3([Sai: sem chaves])
    K -->|sim| RR[CorretoraReal]
    PA --> L[Fluxo 2: laço ao vivo]
    RR --> L
```

## 2. Ciclo ao vivo (Robo.ciclo)

```mermaid
flowchart TD
    S([Início do ciclo]) --> P[Lê posições do estado]
    P --> T[Busca preços atuais]
    T --> SL{Para cada posição:<br/>stop ou alvo tocado?}
    SL -->|sim| F1[Fecha posição]
    SL -->|não| CAP
    F1 --> CAP[Calcula capital]
    CAP --> DL{Perda do dia ≥<br/>perda_diaria_max_pct?}
    DL -->|sim| BLQ[bloqueado = sim<br/>só saídas]
    DL -->|não| OK[bloqueado = não]
    BLQ --> PR
    OK --> PR[Para cada par]
    PR --> CD[Busca candles e remove o aberto]
    CD --> NV{Último candle fechado<br/>já processado?}
    NV -->|sim| PROX
    NV -->|não| GR[Grava ultimo_candle]
    GR --> SG[calcular_sinais]
    SG --> SN{sinal?}
    SN -->|0| PROX
    SN -->|±1| ENT[Fluxo 3: decisão de entrada]
    ENT --> PROX{Mais pares?}
    PROX -->|sim| PR
    PROX -->|não| LG[Loga capital e posições]
    LG --> W[Espera intervalo_segundos]
    W --> S
```

Erros de rede (`NetworkError`, `ExchangeNotAvailable`) e erros da Binance são registrados e o
laço segue no próximo ciclo.

## 3. Decisão de entrada e saída por sinal

```mermaid
flowchart TD
    A([Sinal ±1 num candle novo]) --> B{Há posição no<br/>sentido contrário?}
    B -->|sim| C[Fecha: cruzamento]
    B -->|não| D
    C --> D{Ainda há posição?}
    D -->|sim| Z([Fim])
    D -->|não| E{Compra e permite_long?<br/>ou venda, futuros e permite_short?}
    E -->|não| Z
    E -->|sim| F{Bloqueado pela<br/>perda diária?}
    F -->|sim| Z
    F -->|não| G{Posições abertas ≥<br/>max_posicoes_abertas?}
    G -->|sim| Z
    G -->|não| H[qtd = tamanho_posicao<br/>stop, alvo = precos_saida]
    H --> I{Corretora}
    I -->|paper| J[Simula com slippage e taxa]
    I -->|real/demo| K[Valida mínimo de qtd e valor]
    K -->|abaixo| Z
    K -->|ok| L[create_order market]
    L --> M[Desconta taxa paga na moeda base · spot]
    M --> N{Futuros e<br/>stop_na_corretora?}
    N -->|sim| O[STOP_MARKET reduceOnly]
    N -->|não| Q
    J --> Q[Grava posição e CSV]
    O --> Q
    Q --> Z
```

## 4. Backtest (rodar_backtest)

```mermaid
flowchart TD
    A([Candles do par]) --> B[calcular_sinais]
    B --> C[Para cada candle i ≥ 1]
    C --> D{Sinal do candle i-1<br/>contrário à posição?}
    D -->|sim| E[Fecha na abertura de i]
    D -->|não| F
    E --> F{Sem posição e sinal<br/>de entrada permitido?}
    F -->|sim| G[Abre na abertura de i<br/>com slippage e taxa]
    F -->|não| H
    G --> H{Dentro do candle i:<br/>mínima/máxima tocou stop?}
    H -->|sim| I[Fecha no stop<br/>ou na abertura se houve gap]
    H -->|não| J{Tocou alvo?}
    J -->|sim| K[Fecha no alvo]
    J -->|não| L
    I --> L[Marca curva de capital]
    K --> L
    L --> M{Mais candles?}
    M -->|sim| C
    M -->|não| N[Fecha posição aberta: fim do teste]
    N --> O([Resumo: retorno, buy&hold, operações,<br/>acerto, fator de lucro, drawdown, taxas])
```

Se stop e alvo forem tocados no mesmo candle, o backtest assume o stop (conservador).

## 5. Fluxo-alvo de envio com recuperação (Marco A, proposto)

```mermaid
flowchart TD
    A([Intenção de ordem]) --> B[Transação: política, orçamento,<br/>intenção única, reserva, trabalho pendente]
    B --> C[Emissor: liderança, pausa, idade,<br/>saldo, filtros]
    C --> D[Persiste EM_ENVIO + clientOrderId]
    D --> E[POST /api/v3/order]
    E -->|ACK| F[ABERTA / PARCIAL / PREENCHIDA]
    E -->|rejeição| G[REJEITADA, libera reserva]
    E -->|timeout -1007 / 5xx / queda| H[INCERTA, mantém reserva]
    H --> I[Procura executionReport<br/>consulta ordem por clientOrderId<br/>confronta myTrades]
    I -->|achou| F
    I -->|confirmou ausência| G
    I -->|inconclusivo após N tentativas| J[Encaminha ao operador<br/>conta em conciliação]
    F --> K[Reconciliador: fills, taxas, ledger]
```

Nunca há reenvio automático de criação. Detalhes na
[SPEC-003](../specs/SPEC-003-ciclo-de-ordens.md).
