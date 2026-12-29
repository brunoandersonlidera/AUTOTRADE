# F1 — Exchange falsa e teste que reproduz a falha

**Objetivo**: provar, com teste, a lacuna da SPEC-003 antes de corrigir.
Skills: `/lidera-trade-mapear`, `/lidera-trade-ordens`.

## Deltas
- **F1.D1** — Inventário: listar em `docs/frentes/entregas/F1.D1.md` todos os pontos que criam,
  cancelam ou configuram ordens (arquivo:função:linha), incluindo retentativas implícitas do ccxt.
- **F1.D2** — `tests/fakes.py` com `ExchangeFalsa` (sem rede) que imita a interface ccxt usada
  por `CorretoraReal`: `load_markets`, `market`, `amount_to_precision`, `price_to_precision`,
  `create_order`, `fetch_order`, `fetch_open_orders`, `fetch_my_trades`, `fetch_balance`,
  `fetch_positions`, `cancel_order`, `cancel_all_orders`, `set_leverage`, `set_margin_mode`.
  Deve permitir programar: "aceita a ordem e depois lança `ccxt.RequestTimeout`", rejeição por
  filtro e contar quantas vezes `create_order` foi chamado. Teste que garante que nenhum socket
  é aberto (ex.: monkeypatch de `socket.socket` que falha).
- **F1.D3** — Teste `test_timeout_apos_aceite_nao_perde_posicao`: `ExchangeFalsa` aceita e lança
  timeout; depois um novo `Robo`/`CorretoraReal` é criado sobre o mesmo diretório de estado
  (simula reinício) e roda um ciclo. Esperado (SPEC-003): **1** chamada a `create_order` no total
  e a posição registrada localmente. No código atual o teste **deve falhar**; marque com
  `@pytest.mark.xfail(strict=True, reason="SPEC-003 — corrigido em F2")`.

## Aceite (o revisor confere)
- Suite verde com o xfail estrito (passa a falhar se alguém "corrigir sem querer").
- O teste usa só a exchange falsa e `tmp_path` para estado/logs.
- Inventário bate com o código (o revisor confere linha a linha).
