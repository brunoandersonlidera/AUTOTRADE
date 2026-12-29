# F2 — Intenção durável, clientOrderId e reconciliação no reinício

**Objetivo**: no máximo um envio por decisão, mesmo com timeout e reinício.
Spec: SPEC-003 R1–R7. Skills: `/lidera-trade-ordens`, `/lidera-trade-binance`.

## Deltas
- **F2.D1** — `robo/ordens/repositorio.py` com SQLite (`estado/ordens_<modo>_<mercado>.db`):
  tabela `intencoes` (decision_id PK, client_order_id UNIQUE, simbolo, lado, qtd como TEXT
  decimal, estado, criado_em, atualizado_em, tentativas_consulta). Transições monotônicas
  validadas em código (tabela de transições permitidas) com testes.
- **F2.D2** — `decision_id` determinístico: modo + mercado + símbolo + timestamp do candle + lado.
  `client_order_id` derivado (curto, só caracteres aceitos pela Binance — conferir na doc oficial
  e anotar a data). Passar via `params={"newClientOrderId": ...}`.
- **F2.D3** — `CorretoraReal.abrir`: grava `PREPARADA` → `EM_ENVIO` **antes** da rede; ACK →
  `ABERTA`/`PREENCHIDA` + posição; erro definitivo → `REJEITADA`; timeout/`NetworkError`/5xx →
  `INCERTA` (não grava posição, não reenvia).
- **F2.D4** — Reconciliação no início de cada ciclo e ao iniciar: intenções `EM_ENVIO`/`INCERTA`
  consultam `fetch_order` por client id (e `fetch_my_trades` se preciso). Achou → posição criada.
  "Não encontrada" uma vez não basta: só após N consultas espaçadas vira `REJEITADA`; esgotado
  sem certeza → `EM_CONCILIACAO`, log de alerta e o símbolo bloqueado para novas entradas.
- **F2.D5** — Remover o `xfail` da F1.D3: o teste passa.

## Aceite
- `test_timeout_apos_aceite_nao_perde_posicao` passa: 1 envio, 1 posição.
- Evento/consulta repetida não duplica posição.
- Rejeição por filtro → `REJEITADA`, 0 reenvio.
- Paper continua igual (testes originais verdes).
- `grep -rn create_order robo/` mostra só pontos que passam pelo repositório de intenções.
