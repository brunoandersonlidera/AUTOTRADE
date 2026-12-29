---
name: robo-rodar-backtest
description: Rodar o backtest do robô (pares, timeframe, dias, spot ou futuros, CSV offline) e explicar o resultado em linguagem simples, comparando com buy & hold.
---
# Rodar e interpretar backtest

Pedido do usuário — $ARGUMENTS

## Procedimento
1. Monte o comando. Opções globais vêm antes de `backtest`:
   ```
   python main.py [--mercado spot|futuros] [--pares BTC/USDT,ETH/USDT] [--timeframe 1h] backtest [--dias 180] [--csv arquivo.csv]
   ```
   Sem `--pares`, usa `pares: auto` (top 15 por volume em USDT).
2. Rode. Se a Binance estiver inacessível (ex.: ambiente na nuvem), diga isso e use `--csv` com
   dados que o usuário fornecer; não invente números.
3. Leia a tabela (`logs/backtest_resultado.csv`): `retorno_%`, `buy&hold_%`, `operacoes`,
   `acerto_%`, `fator_lucro`, `drawdown_max_%`, `taxas`.
4. Explique: em quantos pares a estratégia bateu o buy & hold, onde perdeu, peso das taxas,
   pior drawdown. Menos de ~30 operações num par é amostra pequena.
5. Ressalvas obrigatórias: backtest por par isolado (sem limite de posições nem perda diária),
   sem funding em futuros, ordens a mercado com slippage fixo, período único.
6. Se o usuário quiser otimizar, proponha separar período de ajuste e período de validação
   (ver `/lidera-trade-backtest`).

## Entrega
Comando usado, tabela resumida, leitura em 3 a 5 frases, ressalvas e próximo teste sugerido.
Resultados passados não garantem resultados futuros.
