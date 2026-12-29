# Arquivos de paridade

Gerados por `referencia/python/gerar_paridade.py` a partir da referência Python congelada.
**Não edite à mão**: rode o gerador de novo. Ele é reproduzível byte a byte (semente fixa, só
aritmética IEEE, floats com `repr`, quebra de linha LF).

```
.venv\Scripts\python.exe referencia/python/gerar_paridade.py
```

## `candles.csv`

`ts,open,high,low,close,volume`: 1200 candles de 1h a partir de `2026-01-01T00:00:00Z`
(`ts` = abertura do candle, ISO 8601 UTC). Preços e volume com 2 casas. Quatro regimes de 300
candles, nesta ordem:

| Regime | Deriva/candle | Variação máx. do fechamento | Gap de abertura |
|---|---|---|---|
| alta | +0,15 % | ±0,6 % | não |
| baixa | −0,15 % | ±0,6 % | não |
| lateral | 0 | ±0,6 % | não |
| volátil | 0 | ±2,5 % | 15 % dos candles, até ±2 % |

Fora dos gaps, `open` é igual ao `close` anterior. Sempre vale `low ≤ min(open, close)` e
`high ≥ max(open, close)`.

## `sinais_ema_9_21.csv` e `sinais_ema_9_21_filtro200.csv`

Saída de `calcular_sinais` com EMA 9/21, sem filtro e com filtro de tendência EMA 200:
`ts,ema_rapida,ema_lenta,sinal,permite_long,permite_short`. O arquivo com filtro tem também
`ema_tendencia`.

- EMA ausente (antes de `n` valores) = campo vazio.
- `sinal`: `1` compra, `-1` venda, `0` nada. `permite_*`: `true`/`false`.
- Sem filtro, `permite_long` e `permite_short` são sempre `true`. Com filtro, enquanto a EMA 200
  não existe, as duas são `false` (comparação com NaN, como no pandas).

## `backtest_*.json`

`rodar_backtest` sobre `candles.csv` com o `config.yaml` da referência (EMA 9/21 sem filtro,
risco 1 %, stop 3 %, sem take profit, alocação máx. 25 %, alavancagem 2 nos futuros, taxas
0,10 %/0,05 %, slippage 0,05 %, capital 1000).

`backtest_spot_alvo6.json` e `backtest_futuros_alvo6.json`: mesmos candles e parâmetros, mas com
`take_profit_pct: 6`, para cobrir a saída por `alvo` (spot: 2 alvos; futuros: 6). Nenhum candle
desses dados toca stop e alvo juntos, e nenhum alvo é executado no gap de abertura. Essas duas
regras ficam para testes unitários na R3.

- `parametros`: os valores usados.
- `resumo`: exatamente o que `Resultado.resumo()` devolve (já arredondado).
- `metricas_brutas`: as mesmas métricas sem arredondar, para comparar com tolerância de 0,01 p.p.
- `operacoes`: `lado` (1/−1), `entrada_ts`, `entrada`, `qtd`, `saida_ts`, `saida`,
  `motivo` (`cruzamento` | `stop` | `alvo` | `fim do teste`), `resultado` (líquido de taxas).
