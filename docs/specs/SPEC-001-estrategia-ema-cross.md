# SPEC-001 — Estratégia EMA Cross

- Estado: implementada · Código: `robo/estrategia.py`, `robo/indicadores.py`
- Testes (referência Python): `test_sinais_alternam_e_batem_com_cruzamento`, `test_sem_sinal_antes_da_ema_lenta_existir`
- Testes (Rust, `crates/estrategia`): paridade `paridade_ema_9_21_sem_filtro`, `paridade_ema_9_21_com_filtro_200`;
  `sinais_alternam_e_cobrem_os_dados`, `sem_sinal_antes_da_ema_lenta_existir`,
  `sem_ema_de_tendencia_nenhuma_entrada_e_permitida`, `alterar_ultimo_candle_nao_muda_sinais_anteriores`,
  `empate_serie_constante_sem_sinal`, `empate_conta_como_nao_acima`, `empate_com_filtro_nao_permite_entrada`,
  `candle_aberto_e_recusado`

## Objetivo
Gerar sinais de compra e venda a partir do cruzamento de duas EMAs do fechamento.

## Entradas
DataFrame indexado por `ts` (UTC) com `open, high, low, close, volume`, apenas candles fechados.
Configuração `estrategia` (ver docs/architecture/estrategia-ema-cross.md).

## Saídas
O mesmo DataFrame com `ema_rapida`, `ema_lenta`, `sinal` ∈ {1, −1, 0}, `permite_long`,
`permite_short` e, com filtro, `ema_tendencia`.

## Requisitos
- R1. A EMA DEVE ser ausente até existirem `período` candles.
- R2. `sinal = 1` DEVE ocorrer só no candle em que `ema_rapida > ema_lenta` passa de falso a verdadeiro, com as duas EMAs lentas válidas no candle atual e no anterior. `sinal = −1` no caso inverso.
- R3. O cálculo do candle *i* NÃO DEVE depender de candles posteriores a *i*.
- R4. Sinais DEVEM alternar (não há dois sinais iguais seguidos).
- R5. Com `filtro_tendencia`, `permite_long = close > ema_tendencia` e `permite_short = close < ema_tendencia`; sem filtro, ambos verdadeiros. Enquanto a EMA de tendência não existe (aquecimento), ambos DEVEM ser falsos.
- R8. **Empate exato** conta como "não acima": `ema_rapida == ema_lenta` não está acima (comparação estrita), então sair de um empate para baixo não gera venda e sair para cima gera compra. No filtro, `close == ema_tendencia` não permite long nem short. (Igual ao Python, onde `>` e `<` são estritos.)
- R9. A estratégia DEVE recusar candle não fechado (no Rust, erro `CandleAberto`), em vez de confiar que quem chama filtrou.
- R6. A configuração DEVE ser rejeitada se `ema_rapida >= ema_lenta`.
- R7. Execução (backtest e ao vivo) DEVE ocorrer na abertura do candle seguinte ao sinal.

## Critérios de aceite
- Série sintética com tendência de alta e de baixa produz sinais alternados nos cruzamentos.
- Alterar o último candle não altera `sinal` dos candles anteriores (R3): `alterar_ultimo_candle_nao_muda_sinais_anteriores` (proptest, com e sem filtro).
- Paridade exata de `sinal`, `permite_long` e `permite_short` com `testdata/paridade/sinais_*.csv`; EMAs com erro < 1e-9.
- Empate (R8): série constante sem sinal; constante seguida de queda sem sinal; constante seguida de alta = uma compra no 1º candle de alta; com filtro, nenhuma entrada permitida. Valores conferidos rodando `calcular_sinais` da referência nas mesmas séries.

## Fora do escopo
Outras estratégias, combinação de sinais, IA.
