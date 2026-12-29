---
name: robo-rodar-backtest
description: Rodar o backtest do robô (Rust ou referência Python; pares, timeframe, spot ou futuros, CSV offline) e explicar o resultado em linguagem simples, comparando com buy & hold.
---
# Rodar e interpretar backtest

Pedido do usuário — $ARGUMENTS

## Procedimento
1. Escolha a implementação:
   - Rust (a partir da R3): `cargo run -p autotrade -- backtest --csv arquivo.csv [--mercado spot|futuros] [--timeframe 1h]`
   - Referência Python: em `referencia/python/` (ou na raiz antes da R0),
     `python main.py [--mercado ...] [--pares BTC/USDT,ETH/USDT] [--timeframe 1h] backtest [--dias 180] [--csv arquivo.csv]`
2. Rode. Se a Binance estiver inacessível, diga isso e use `--csv`; não invente números.
3. Leia `logs/backtest_resultado.csv`: retorno, buy & hold, operações, acerto, fator de lucro,
   drawdown máximo, taxas.
4. Explique: em quantos pares bateu o buy & hold, onde perdeu, peso das taxas, pior drawdown.
   Menos de ~30 operações num par é amostra pequena.
5. Ressalvas: backtest por par (sem limite de posições nem perda diária), sem funding em futuros,
   slippage fixo, período único.
6. Para otimizar, separe período de ajuste e de validação (`/lidera-trade-backtest`).

## Entrega
Comando usado, tabela resumida, leitura em 3 a 5 frases, ressalvas e próximo teste sugerido.
Resultados passados não garantem resultados futuros.
