# SPEC-001 — Estratégia EMA Cross

- Estado: implementada · Código: `robo/estrategia.py`, `robo/indicadores.py`
- Testes: `test_sinais_alternam_e_batem_com_cruzamento`, `test_sem_sinal_antes_da_ema_lenta_existir`

## Objetivo
Gerar sinais de compra e venda a partir do cruzamento de duas EMAs do fechamento.

## Entradas
DataFrame indexado por `ts` (UTC) com `open, high, low, close, volume`, apenas candles fechados.
Configuração `estrategia` (ver docs/estrategia-ema-cross.md).

## Saídas
O mesmo DataFrame com `ema_rapida`, `ema_lenta`, `sinal` ∈ {1, −1, 0}, `permite_long`,
`permite_short` e, com filtro, `ema_tendencia`.

## Requisitos
- R1. A EMA DEVE ser ausente até existirem `período` candles.
- R2. `sinal = 1` DEVE ocorrer só no candle em que `ema_rapida > ema_lenta` passa de falso a verdadeiro, com as duas EMAs lentas válidas no candle atual e no anterior. `sinal = −1` no caso inverso.
- R3. O cálculo do candle *i* NÃO DEVE depender de candles posteriores a *i*.
- R4. Sinais DEVEM alternar (não há dois sinais iguais seguidos).
- R5. Com `filtro_tendencia`, `permite_long = close > ema_tendencia` e `permite_short = close < ema_tendencia`; sem filtro, ambos verdadeiros.
- R6. A configuração DEVE ser rejeitada se `ema_rapida >= ema_lenta`.
- R7. Execução (backtest e ao vivo) DEVE ocorrer na abertura do candle seguinte ao sinal.

## Critérios de aceite
- Série sintética com tendência de alta e de baixa produz sinais alternados nos cruzamentos.
- Alterar o último candle não altera `sinal` dos candles anteriores (R3) — **teste a criar**.

## Fora do escopo
Outras estratégias, combinação de sinais, IA.
