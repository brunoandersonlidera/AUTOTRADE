# F4 — Fills, taxas, cancelamento parcial e cancelamento por id

**Objetivo**: contabilizar cada negócio uma vez e não mexer em ordens alheias.
SPEC-003 R8–R11. Skill: `/lidera-trade-conciliacao`.

## Deltas
- **F4.D1** — Tabela `fills` (chave: conta + símbolo + trade_id), comissão e ativo da comissão.
  Fill repetido é ignorado.
- **F4.D2** — Cancelamento parcial: reserva 20, fill 0,5 × 10 = 5, cancelamento → libera 15.
  Taxa em terceiro ativo (ex.: BNB) vira lançamento próprio e não reduz a quantidade da base.
- **F4.D3** — Futuros: `CorretoraReal` guarda o id da ordem STOP que criou e, ao fechar, cancela
  só essa ordem (`cancel_order`), não `cancel_all_orders`. Teste: ordem manual no mesmo par
  continua aberta na exchange falsa.

## Aceite
- Os cenários de `docs/lidera-auto-trade/cenarios.py` reproduzidos com o código real do robô.
- Teste da ordem manual preservada passa.
