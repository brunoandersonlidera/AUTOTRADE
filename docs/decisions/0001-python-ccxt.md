# ADR 0001 — Python + ccxt como stack do robô

- Data: 01/10/2026 (registrado em 29/12/2026)
- Estado: aceito

## Contexto

O robô precisava operar spot e futuros da Binance, rodar backtest com o mesmo código da execução e
ser fácil de ajustar pelo usuário.

## Decisão

Python com **ccxt** (clientes `binance` e `binanceusdm`, modo demo), **pandas** para candles e
indicadores, **PyYAML** para configuração e **python-dotenv** para chaves.

## Consequências

- Um só código para backtest, paper e real; troca de exchange facilitada pela interface do ccxt.
- O ccxt esconde detalhes da API (ex.: `newClientOrderId`, códigos -1007). O Marco A precisa
  conferir essas semânticas na documentação oficial da Binance.
- O guia sugere Rust + PostgreSQL para projeto novo; preservamos a stack enquanto ela passar nos
  testes, como o próprio guia recomenda.
