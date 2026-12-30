# Retomada — Lidera Auto Trade

Registro para a próxima sessão. Confira o diff real antes de confiar nestas notas.

## 30/12/2026 — dev: R4.D5 (EM REVISÃO)

**Commits**: `9f47a55` revisões R4.D3 (APROVADO) e R4.D4 (AJUSTAR), SPEC-003 R15/R16; `72544e3`
R4.D5 (R16 atômico em `inserir_entrada`, R15 no domínio, no emissor e no reconciliador, testes
de conferência e de relógio voltando); entrega `docs/frentes/entregas/R4.D5.md`.

**Resultados**: fmt e clippy verdes; 190 testes Rust; pytest 10; 12 mutações (11 pegas, 1 em
código inalcançável, que foi removido).

**Próxima ação**: aguardar a revisão da R4.D5. A R4 fecha com o APROVADO dela; só então a R5.

## 30/12/2026 — dev: R4 completa (EM REVISÃO)

**Quem**: o Claude do VS Code, em `/loop 10m` (cron da sessão, a cada 10 min).

**Commits**:
- `f93cf29` R4.D1 (`autotrade-exchange`: trait `Exchange` e `ExchangeFalsa`) e `99acd25` entrega.
- `30d649b` R4.D2 (`autotrade-armazenamento`: SQLite, WAL e migrações) e `2c2cc7c` entrega.
- `6f810bf` revisões R4.D1/R4.D2 (APROVADO) e STATUS do revisor.
- `57cd918`: ajustes pedidos nas revisões (`Fill` no domínio, chaves completas, pastas
  temporárias da CLI, SPEC-005).
- `5c2a882` R4.D3 (emissor: `decision_id`/`client_order_id`, um envio) e `875bece` entrega.
- `836bc45` R4.D4 (reconciliador, migração 2, comando do operador, bloqueio por símbolo) e
  `8f09836` entrega.

**Resultados**: fmt e clippy verdes; 183 testes Rust; pytest 10. Mutações de cada delta
listadas nas entregas.

**Pendências registradas**:
- O revisor decide se a SPEC-003 ganha `EM_ENVIO → EXPIRADA/CANCELADA`.
- Reserva (liberar e converter) na R5; CLI do operador e parâmetros do reconciliador no TOML na
  R7; regex de futuros do `newClientOrderId` a reconferir no navegador.

**Aviso**: apareceu uma pasta `.secret/` não rastreada na raiz. Não foi lida nem versionada.
Convém pô-la no `.gitignore`.

**Próxima ação**: aguardar a revisão da R4.D3 e da R4.D4. Não começar a R5 antes do APROVADO da
R4.

## 30/12/2026 — dev: R3 (EM REVISÃO)

**Quem**: o Claude do projeto fez a R3 como dev, no lugar do Claude do VS Code (o dono não queria
mais copiar e colar). O do VS Code não tinha começado.

**Commits**: `bbcfa64` revisão R2.D3 e README/STATUS do revisor · `00c318a` R3.D1
(`autotrade-backtest` em `Decimal`; `tamanho_posicao` e `precos_saida` no `autotrade-risco`;
testes obrigatórios de stop e alvo no mesmo candle e alvo no gap) · `0e4cef2` R3.D2 (leitor de CSV
e paridade com os quatro `backtest_*.json`: operações idênticas, erro < 1e-13) · `7cf1e3e` R3.D3
(`autotrade backtest --csv`, grava `logs/backtest_resultado.csv` igual ao Python).

**Resultados**: fmt/clippy verdes; 101 testes Rust; pytest 10.

**Pendências registradas**: download de candles (`backtest` sem `--csv`, `--pares`, `--dias`) na
R6; `paper`/`real` na R7; R13 no começo da R4; `zeroize` na R6.

**Ajuste**: R3.D1 voltou como AJUSTAR (4 mutações de fronteira não pegas; R3.D2 e R3.D3
aprovadas). Feito em `da05cda` (R3.D4: stop vendido e alvos no nível exato, último ponto da curva
no fim do teste; cada teste pega a mutação correspondente). 105 testes Rust.

**Próxima ação**: aguardar a revisão da R3.D4. Não começar a R4 antes do APROVADO.

## 30/12/2026 — dev: R2 (EM REVISÃO)

**Contexto**: publicado no GitHub (público, MIT) em `bffdc7e`, por HTTPS; e-mail de autor é o
noreply. O agente SSH temporário foi encerrado e o `core.sshCommand` removido (o `origin` é
HTTPS). Os backups com o e-mail antigo estão em `D:\Sites\_backups\` (só locais).

**Commits**: `e45594f` revisões e specs do revisor (SPEC-003 R13/R14, SPEC-005, SPEC-006) ·
`b7dea35` R2.D1 (`autotrade-indicadores`: EMA/SMA lote e incremental, EMA bit a bit igual ao
pandas) · `a01c392` R2.D2 (`autotrade-estrategia`: `Estrategia` + `EmaCross`, paridade exata de
sinais).

**Resultados**: fmt/clippy verdes; testes dominio 36, indicadores 9, estrategia 10; pytest 10.

**Pendências registradas**: R13 (saídas de `EM_CONCILIACAO`) no começo da R4; testes de stop+alvo
no mesmo candle e alvo no gap obrigatórios na R3.D1; `zeroize` na R6; registrar na SPEC-002 as
diferenças de validação da config (R1.D2).

**Ajuste**: R2.D2 voltou como AJUSTAR (empate não coberto); feito em `2fa0f4f` (R2.D3: 3 testes de
empate que pegam as duas mutações do revisor, SPEC-001 R8/R9, SPEC-005 com `Result`).

**Próxima ação**: aguardar a revisão R2.D3; com a R2 APROVADA, começar a R3.D1 (crate
`autotrade-backtest`).

## 29/12/2026 — dev: R0.D4 e R1 (EM REVISÃO)

**Commits**: `b19de40` R0.D4 (backtest com alvo 6 %: 2 alvos no spot, 6 nos futuros; nenhum
candle com stop e alvo juntos, lacuna para teste unitário na R3) · `3f1e2b9` R1.D1 (crate
`autotrade-dominio`: tipos, `EstadoOrdem` com tabela da SPEC-003, `Intencao`) · `7188080` R1.D2
(`config/autotrade.toml`, `dominio::config`, `Credenciais`/`Segredo`).

**Resultados**: fmt/clippy verdes; `cargo test --workspace` com 36 testes no domínio; pytest da
referência 10 passed. O domínio depende só de chrono, rust_decimal, serde, thiserror e toml.

**Perguntas abertas ao revisor**: saídas de `EM_CONCILIACAO` (R1.D1); config dentro do
`autotrade-dominio` em vez de crate próprio; validações a mais na config (lista na R1.D2);
`zeroize` para `Segredo`.

**Próxima ação**: aguardar as revisões R0.D4, R1.D1 e R1.D2; tratar AJUSTAR; com a R1 APROVADA,
começar a R2.D1 (crate `autotrade-indicadores`: EMA/SMA em lote e incremental).

## 29/12/2026 — dev: R0 completa (EM REVISÃO)

**Commits**: `49583d6` linha de base · `ab6aabb` plano Rust (revisor) + entregas F0 ·
`0b34e78` R0.D1 · `99dd088` R0.D2 · `b100d40` R0.D3 (+ commits de entrega).
Correção da nota abaixo: o hash da linha de base é `49583d6`, e o `.gitattributes` só foi
criado na R0.D3 (`testdata/** -text`); na F0 ficou `core.autocrlf=false` no repositório.

**Ambiente local (Windows 11)**: `.venv` com Python 3.12.10 (ccxt 4.6.0, pandas 3.1.2,
pytest 9.2.0); Visual Studio Build Tools 2026 (carga C++) e rustup com
`stable-x86_64-pc-windows-msvc` = rustc 1.101.0. O cargo fica em `%USERPROFILE%\.cargo\bin`.

**Módulos**: Python movido para `referencia/python/` (sem mudar código) e
`referencia/python/gerar_paridade.py` novo; workspace Cargo com 10 crates vazios
(`crates/*`), lints `unsafe_code=forbid` e `unwrap/expect` proibidos fora de testes;
`testdata/paridade/` com 1200 candles (alta, baixa, lateral, volátil com gaps), sinais 9/21
com e sem filtro 200 e backtest spot/futuros.

**Comandos e resultados**: pytest da referência 10 passed; cenários 6 OK; `cargo fmt --check`,
`clippy -D warnings`, `cargo test --workspace` verdes; gerador reproduzível (3 execuções com
SHA-256 iguais, hashes em `docs/frentes/entregas/R0.D3.md`).

**Perguntas abertas ao revisor**: R0.D3 (arquivo de backtest com take profit para cobrir
`alvo`; colunas extras `ema_tendencia` e `metricas_brutas`).

**Próxima ação**: aguardar `docs/frentes/revisoes/R0.D2.md` e `R0.D3.md`; tratar AJUSTAR; com a
R0 APROVADA, começar a R1.D1 (crate `autotrade-dominio`).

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
