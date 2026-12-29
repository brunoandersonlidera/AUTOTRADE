---
name: robo-nova-estrategia
description: Adicionar ou alterar uma estratégia ou indicador do robô EMA Cross mantendo a interface calcular_sinais, sem olhar o futuro e com testes.
---
# Nova estratégia ou indicador no robô

Pedido do usuário — $ARGUMENTS

Leia `CLAUDE.md`, `docs/estrategia-ema-cross.md` e `specs/SPEC-001-estrategia-ema-cross.md`.
Para indicadores com fórmula padronizada, siga também `/lidera-trade-indicadores`.

## Procedimento
1. Escreva a regra em português simples (quando compra, quando vende, quais parâmetros) e
   confirme com o usuário se houver ambiguidade.
2. Indicador novo vai em `robo/indicadores.py` como função pura sobre `pd.Series`, ausente
   durante o aquecimento. Crie teste com valores calculados à mão.
3. A estratégia DEVE devolver o `df` com `sinal` (1, −1, 0), `permite_long` e `permite_short`.
   Se for alternativa ao EMA Cross, adicione `estrategia.tipo` no `config.yaml` (padrão
   `ema_cross`) e escolha a função em `calcular_sinais`, sem mudar o comportamento atual.
4. Parâmetros novos entram no `config.yaml` com comentário e validação em `robo/config.py`.
5. Ajuste `candles_minimos` se a estratégia precisar de mais histórico.
6. Teste de não olhar o futuro: alterar o último candle não muda sinais anteriores.
7. Rode `python -m pytest` e um backtest offline com CSV sintético.
8. Atualize `docs/estrategia-ema-cross.md` (ou crie `docs/estrategia-<nome>.md`) e a spec.

## Aceitação
Todos os testes passam, o EMA Cross padrão produz exatamente os mesmos sinais de antes, e a nova
estratégia tem teste de valor e de não olhar o futuro.

## Entrega
Arquivos alterados, regra implementada, saída dos testes e ressalvas. Sem recomendação de operar
dinheiro real.
