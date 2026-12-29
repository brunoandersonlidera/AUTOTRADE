# Gestão de risco

Código: `robo/risco.py`, checagens em `robo/robo.py` e validações em `robo/config.py`.
Especificação: [SPEC-002](../specs/SPEC-002-gestao-de-risco.md).

## Regras e padrões (`config.yaml → risco`, `futuros`)

| Regra | Chave | Padrão | Onde vale |
|---|---|---|---|
| Risco por operação | `risco_por_operacao_pct` | 1% do capital | backtest e ao vivo |
| Stop loss | `stop_loss_pct` | 3% da entrada (> 0 obrigatório) | backtest e ao vivo |
| Take profit | `take_profit_pct` | desligado | backtest e ao vivo |
| Teto por posição | `max_alocacao_por_posicao_pct` | 25% do capital × alavancagem | backtest e ao vivo |
| Posições abertas | `max_posicoes_abertas` | 5 | só ao vivo |
| Perda diária | `perda_diaria_max_pct` | 5% (dia UTC) | só ao vivo |
| Alavancagem | `futuros.alavancagem` | 2x (1 a 125 aceitos) | futuros |
| Margem | `futuros.modo_margem` | isolated | futuros real |
| Stop na corretora | `futuros.stop_na_corretora` | true | futuros real |

## Fórmula do tamanho

```
risco_valor = capital × risco_por_operacao_pct
nocional    = min(risco_valor / stop_loss_pct,  capital × max_alocacao_por_posicao_pct × alavancagem)
quantidade  = nocional / preço
```

### Exemplo (capital 1.000 USDT, BTC a 50.000)

| | Spot (1x) | Futuros (2x) |
|---|---|---|
| Risco aceito | 10 | 10 |
| Nocional pelo risco (10 / 3%) | 333,33 | 333,33 |
| Teto (25% × alavancagem) | 250 | 500 |
| Nocional usado | **250** | **333,33** |
| Quantidade | 0,005 BTC | 0,00667 BTC |
| Perda se o stop bater (sem taxas) | 7,50 | 10,00 |

## Stop

- Vigiado pelo robô a cada ciclo com o último preço (`intervalo_segundos`, padrão 60 s). Entre
  ciclos o preço pode passar do stop.
- Em futuros reais, uma ordem `STOP_MARKET reduceOnly` protege a posição mesmo com o robô parado.
- No spot real **não** há stop na corretora: se o robô cair, a posição fica sem proteção.

## Perda diária

No primeiro ciclo de cada dia UTC grava-se `capital_inicio_dia`. Se o capital cair abaixo de
`capital_inicio_dia × (1 − perda_diaria_max_pct)`, novas entradas são ignoradas até o dia seguinte.
Saídas e stops continuam.

## Lacunas conhecidas

- Não há reserva de orçamento entre pares: o tamanho usa o capital total, então várias entradas no
  mesmo ciclo somam exposição até `max_posicoes_abertas × teto`.
- Valores em `float`, não em decimal exato.
- Sem política versionada nem bloqueio por falta de limite (previsto no guia, Marco A).
