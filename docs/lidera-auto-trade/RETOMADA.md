# Retomada — Lidera Auto Trade

Registro para a próxima sessão. Confira o diff real antes de confiar nestas notas.

## 29/12/2026 — decisão: reescrever em Rust

- O dono escolheu reescrever tudo em Rust. Python congelado como referência (`referencia/python/`
  a partir da R0). Plano: `docs/frentes/STATUS.md` e `frentes-rust.md`; arquitetura: SPEC-005;
  decisão: ADR 0003.
- Estado no momento da decisão: dev tinha feito `git init`, commit da linha de base
  (`4472231`), `.gitattributes`, `.gitignore` com o zip, e criado o `.venv`.
- F0–F5 (plano Python) substituídas por R0–R9.

## 29/12/2026 — estruturação do projeto

**Feito**
- Código do robô EMA Cross trazido para `D:\Sites\AUTOTRADE` (sem alterações de lógica).
- Criados README, CLAUDE.md, `docs/` (arquitetura, fluxogramas, estratégia, risco, operação,
  roteiro, ADRs), `specs/` (SPEC-001 a 004), agents (4), duas skills do robô e `settings.json` em `ferramentas/claude/` (instalar com `py -3 ferramentas/instalar_claude.py --aplicar`, pois a gravação remota em `.claude/` é bloqueada).
- Pacote Lidera: skills `lidera-trade-*` já estavam em `.claude/skills` e foram mantidas como
  estavam; guia e `cenarios.py` copiados para `docs/lidera-auto-trade/`.

**Evidências** (rodado na nuvem, Python 3.13, sem rede)
- `python -m pytest` → 10 passed.
- `python -I docs/lidera-auto-trade/cenarios.py` → 6 testes OK.

**Não executado**
- Backtest e paper com dados reais (a nuvem não alcança a Binance). Rodar no computador local.
- Nenhum acesso a conta, chave ou ambiente real.

**Lacunas encontradas no inventário (entrada do Marco A)**
1. `CorretoraReal.abrir` chama `create_order` sem `clientOrderId` estável e sem gravar a intenção
   antes; timeout após aceite deixa posição na Binance sem registro local.
2. `ultimo_candle` é gravado antes da ordem: evita segundo envio no mesmo candle, mas a decisão
   se perde se o envio falhar de verdade.
3. Em futuros, `fechar` usa `cancel_all_orders(par)`, que cancela também ordens manuais.
4. No spot real não há stop na corretora; o stop depende do robô estar rodando.
5. Sem reserva de orçamento entre pares; valores em `float`.
6. Backtest por par isolado: não aplica posições máximas nem perda diária; não inclui funding.
7. `fetch_tickers` falhando cai para um `fetch_ticker` por par (mais chamadas, sem controle de limite).

**Próxima ação**
`/lidera-trade-mapear` para confirmar este inventário e, em seguida, `/lidera-trade-ordens` com
o teste "timeout após aceite + reinício = um envio" falhando antes da correção.
