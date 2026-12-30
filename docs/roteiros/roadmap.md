# Roteiro

Segue a ordem de dependência do guia Lidera (seção 2). Nenhum marco libera dinheiro real por si.

> **Reescrita em Rust (29/12/2026)**: os marcos são entregues pelas frentes R0–R9 de
> [frentes/frentes-rust.md](../frentes/frentes-rust.md). R0–R3 recriam o Marco 0 em Rust com paridade;
> R4–R7 entregam o Marco A; R8 futuros; R9 fechamento. Os itens abaixo continuam como critérios.

```mermaid
flowchart LR
    Z[Marco 0<br/>Robô EMA Cross<br/>✅] --> A[Marco A<br/>Recuperação de ordens]
    A --> B[Marco B<br/>Mercado e sinais]
    B --> C[Marco C<br/>Modelos e simulação]
    C --> D[Marco D<br/>Homologação]
    D -.->|fora deste pacote| P[Ativação real]
```

## Marco 0 — Base (concluído)

EMA Cross, backtest, paper, real com demo e travas, 10 testes sem rede.

## Marco A — Recuperação de ordens (próximo)

Skills: `/lidera-trade-mapear`, `/lidera-trade-ordens`, `/lidera-trade-risco`,
`/lidera-trade-conciliacao`, `/lidera-trade-binance`. Spec: [SPEC-003](../specs/SPEC-003-ciclo-de-ordens.md).

- [ ] Inventário de todos os pontos que criam ou cancelam ordens (`CorretoraReal.abrir`, `fechar`, `_enviar_stop`, `_preparar_futuros`).
- [ ] Adaptador falso de exchange para testes de ordens.
- [ ] Persistência local (SQLite) com intenção única por `decision_id` e `clientOrderId` estável.
- [ ] Estado `EM_ENVIO` gravado antes da chamada; `INCERTA` em timeout.
- [ ] Reconciliação após reinício: consulta por `clientOrderId`, `myTrades`, sem reenvio.
- [ ] Reserva de orçamento transacional (duas de 60 não reservam 120 com orçamento 100).
- [ ] Decimais exatos no caminho de ordens.
- [ ] Teste: timeout após aceite + reinício = um envio, uma posição.

## Marco B — Mercado e sinais

Skills: `/lidera-trade-mercado`, `/lidera-trade-indicadores`, `/lidera-trade-sinais`.
Spec: [SPEC-004](../specs/SPEC-004-contratos-de-dados.md).

- [ ] `MarketEvent` com `event_at`, `received_at`, `available_at`, sequência e fonte.
- [ ] Candles fechados com procedência; detecção de lacuna e pausa da decisão.
- [ ] Indicadores com cálculo em lote igual ao incremental (EMA, RSI de Wilder, ATR...).
- [ ] `Signal` com id, versão, validade e política de conflito.

## Marco C — Modelos e simulação

Skills: `/lidera-trade-backtest`, `/lidera-trade-ia`.

- [ ] Backtest de carteira (limites de posições e perda diária também no histórico).
- [ ] Janelas progressivas e teste final reservado; relatório por janela.
- [ ] Comparar sem operações × EMA Cross × variante com IA, com custos e atraso maiores.

## Marco D — Homologação

Skill: `/lidera-trade-operacao`.

- [ ] Replay × paper × testnet × modo sombra (calcula intenções sem enviar).
- [ ] Limites aprovados, responsáveis, incidentes simulados e plano de retorno documentados.
