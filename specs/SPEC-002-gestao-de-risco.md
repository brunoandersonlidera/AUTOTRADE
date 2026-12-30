# SPEC-002 — Gestão de risco

- Estado: implementada com lacunas · Código: `robo/risco.py`, `robo/robo.py`, `robo/config.py`
- Testes: `test_tamanho_posicao_respeita_risco_e_teto`, `test_precos_saida`, `test_stop_loss_limita_perda`

## Requisitos implementados
- R1. Quantidade = `min(capital × risco% / stop%, capital × teto% × alavancagem) / preço`.
- R2. Stop = `entrada × (1 − lado × stop%)`; alvo opcional `entrada × (1 + lado × tp%)`.
- R3. `stop_loss_pct` DEVE ser > 0; alavancagem DEVE estar entre 1 e 125.
- R4. Ao vivo, NÃO DEVE abrir posição se `max_posicoes_abertas` foi atingido.
- R5. Ao vivo, NÃO DEVE abrir posição quando o capital cair `perda_diaria_max_pct` abaixo do capital no início do dia UTC; saídas continuam.
- R6. Stops e alvos DEVEM ser verificados a cada ciclo antes dos sinais.
- R7. Futuros reais com `stop_na_corretora` DEVEM enviar `STOP_MARKET reduceOnly`.
- R8. Spot NÃO DEVE abrir posição vendida.
- R9. No backtest, stop e alvo no mesmo candle DEVEM resolver como stop.

## Requisitos pendentes (Marco A, guia seções 4 e 7)
- P1. Reserva de orçamento atômica, consolidada entre pares e estratégias.
- P2. Política de risco versionada; faltando limite obrigatório, bloquear aumento de exposição.
- P3. Checagem final antes do envio: idade do dado, desvio de preço, estado operacional.
- P4. Separar pausa de novas ordens, cancelamento e encerramento de posição.
- P5. Valores monetários em decimal exato.
- P6. Limites de carteira também no backtest.

## Critérios de aceite dos pendentes
- Duas solicitações de 60 com orçamento 100 não reservam 120 (inclusive concorrentes).
- Falha entre reserva e envio não perde nem duplica a reserva.

## Decisões do revisor (30/12/2026, revisão R5)
- P7. O **orçamento** limita a exposição comprometida: o restante das reservas ativas **mais** o
  valor convertido de posições ainda abertas. A parte convertida só volta ao orçamento quando a
  posição é encerrada (fills de saída ou stop), na proporção da quantidade encerrada. Sem isso,
  com orçamento 100, uma entrada de 60 preenchida liberaria espaço para outra de 60, e assim por
  diante.
- P8. A base da **perda diária** (`capital_inicio` do dia UTC) DEVE ser gravada no banco, por
  venue, ambiente e conta. Reiniciar o robô no mesmo dia não pode trocar a base pelo capital do
  momento (a referência Python grava em `estado/`).
- Aceites novos: com orçamento 100, entrada de 60 preenchida + nova entrada de 60 → recusada;
  depois da saída preenchida → aceita. Perda de 6 % no dia, reinício (nova conexão) → entrada
  continua bloqueada.
