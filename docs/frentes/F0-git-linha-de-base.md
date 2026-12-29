# F0 — Git e linha de base

**Objetivo**: ter histórico para revisar cada delta.

## Deltas
- **F0.D1** — `git init`, conferir que `.gitignore` exclui `.env`, `estado/`, `logs/`, `dados/`.
  Primeiro commit com o estado atual ("linha de base: robô EMA Cross + docs").
  Não commitar `Lidera-Auto-Trade-Skills.zip` (adicionar ao `.gitignore`).
- **F0.D2** — Criar `.venv`, instalar `requirements.txt`, rodar `python -m pytest` e
  `python -I docs/lidera-auto-trade/cenarios.py`; colar a saída na entrega.

## Aceite
- `git status` limpo após o commit; `git ls-files` não lista `.env` nem o zip.
- 10 testes passando e 6 cenários OK no computador local (Python e versão anotados).
