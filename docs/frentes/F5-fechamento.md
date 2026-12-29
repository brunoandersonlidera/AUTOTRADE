# F5 — Fechamento do Marco A

## Deltas
- **F5.D1** — Migração: posições em `estado/*.json` existentes são importadas para o SQLite sem
  perda (teste com JSON de exemplo).
- **F5.D2** — Atualizar `specs/SPEC-003`, `docs/arquitetura.md`, `docs/fluxogramas.md`,
  `docs/operacao.md` (incidentes) e `docs/lidera-auto-trade/RETOMADA.md`.
- **F5.D3** — Rodar no computador local: `python -m pytest`, um backtest offline com CSV e
  `python main.py paper` por ~5 minutos; anexar trechos de log (sem dados privados).

## Aceite
- Revisor reexecuta a suíte inteira e confere a documentação contra o código.
- Nenhuma afirmação de aptidão para dinheiro real.
