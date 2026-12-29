# Estratégia EMA Cross

Código: `robo/estrategia.py` e `robo/indicadores.py`. Especificação formal:
[SPEC-001](../specs/SPEC-001-estrategia-ema-cross.md).

## Regras

- **EMA**: `close.ewm(span=período, adjust=False, min_periods=período).mean()`. Antes de
  `período` candles a EMA é ausente e não há sinal.
- **Compra (+1)**: no candle em que a EMA rápida passa a ficar acima da lenta.
- **Venda (−1)**: no candle em que a EMA rápida passa a ficar abaixo da lenta.
- O sinal é lido **no fechamento** e executado **na abertura do candle seguinte**.
- O robô ao vivo descarta o candle que ainda está se formando (`remover_candle_aberto`).
- **Spot**: só posição comprada; o sinal de venda apenas fecha.
- **Futuros**: o sinal de venda fecha a compra e pode abrir posição vendida (e vice-versa).
- **Filtro de tendência** (opcional, `filtro_tendencia: true`): só entra comprado com o fechamento
  acima da EMA de tendência (200) e só vendido abaixo dela. O filtro restringe **entradas**; a saída
  pelo cruzamento contrário continua.

## Parâmetros (`config.yaml → estrategia`)

| Chave | Padrão | Validação |
|---|---|---|
| `ema_rapida` | 9 | menor que `ema_lenta` |
| `ema_lenta` | 21 | — |
| `filtro_tendencia` | false | — |
| `ema_tendencia` | 200 | — |

## Histórico usado ao vivo

`candles_minimos` busca `max(250, 10 × ema_lenta)` candles (com filtro, também `5 × ema_tendencia`),
limitado a 1000, para que a EMA ao vivo convirja para o mesmo valor do gráfico e do backtest.

## Quando funciona e quando não

EMA Cross ganha em tendência e perde em mercado lateral (vários cruzamentos falsos, cada um
pagando taxa e slippage). Use o backtest por par e timeframe e compare com buy & hold antes de
ligar. Sinais derivados do mesmo preço (ex.: EMA e MACD) não são votos independentes.

## Como adicionar outra estratégia

Use a skill `/robo-nova-estrategia`. Contrato: `calcular_sinais(df, cfg_estrategia)` devolve o
`df` com `sinal` ∈ {1, −1, 0}, `permite_long` e `permite_short` booleanos, sem usar dados de
candles futuros.
