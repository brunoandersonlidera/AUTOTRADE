# F3 — Reserva de orçamento transacional

**Objetivo**: entradas simultâneas não ultrapassam o orçamento. SPEC-002 P1.
Skill: `/lidera-trade-risco`.

## Deltas
- **F3.D1** — Tabela `reservas` no mesmo SQLite; reserva criada na mesma transação da intenção
  (`BEGIN IMMEDIATE`). Orçamento = capital × teto por posição × posições máximas (sem mudar os
  defaults). Valores em `Decimal`.
- **F3.D2** — Liberação: `REJEITADA` libera tudo; `PREENCHIDA` converte em exposição; posição
  fechada libera.
- **F3.D3** — Teste de concorrência real: duas threads/processos pedem 60 com orçamento 100 →
  exatamente uma reserva. Teste de queda entre reserva e envio → reserva preservada e intenção
  reconciliada no reinício, sem duplicar.

## Aceite
- Os dois testes acima passam de forma estável (rodar 20 vezes seguidas).
