# Pedido D1 — Reorganizar `docs/` nas pastas pedidas pelo dono

Pedido do dono, de 30/12/2026, com a estrutura das pastas:
architecture, decisions, evidence, inputs, privacy, research, roteiros, runbooks, security,
specs e ux.

**O revisor preparou e testou tudo. Você só roda, confere e faz o commit.** O revisor não move
arquivos no seu disco, para não colidir com o seu trabalho.

## Quando
No próximo intervalo entre deltas, com a árvore limpa (tudo commitado). Não mexe em código Rust.

## Como
```
py -3 -I docs/frentes/pedidos/reorganizar_docs.py
git status
git commit -m "D1: docs/ nas pastas architecture, decisions, specs, runbooks, roteiros, security, privacy, evidence, research, inputs e ux"
```
Depois rode `py -3 ferramentas\instalar_claude.py --aplicar --atualizar`, porque os agents
citam os caminhos novos. Depois atualize o STATUS: `D1 | EM REVISÃO`.

O script imprime `links ok` e sai com código 0. Se aparecer `LINKS QUEBRADOS`, não faça o
commit: desfaça com `git reset --hard HEAD` e avise o revisor numa entrega.
Rodar o script de novo não faz nada.

## O que muda
| De | Para |
|---|---|
| `specs/*` (raiz) | `docs/specs/` |
| `docs/adr/*` | `docs/decisions/` |
| `docs/arquitetura.md`, `fluxogramas.md`, `estrategia-ema-cross.md`, `risco.md` | `docs/architecture/` |
| `docs/operacao.md` | `docs/runbooks/` |
| `docs/roadmap.md` | `docs/roteiros/` |
| — | `README.md` novos em `evidence/`, `inputs/`, `privacy/`, `research/`, `security/` e `ux/` |

**Corrigidos:**
- os links Markdown relativos de todos os `.md`;
- os caminhos citados em `README.md`, `CLAUDE.md`, `PROMPT-DEV.md`, `.claude/agents`, `ferramentas/claude` e na skill `robo-nova-estrategia`;
- a árvore do `README.md`;
- o índice `docs/README.md`.

**Ficam onde estão:**
- `docs/frentes/`, porque é o seu fluxo; nela só os links mudam.
- `docs/lidera-auto-trade/`: é o pacote do dono, e `instalar.py`, `CLAUDE.md` e as skills `lidera-trade-*` usam esse caminho. `inputs/README.md` aponta para lá.
- O histórico das entregas e revisões: só os links relativos são corrigidos, e o texto fica como foi escrito.

## Conferido pelo revisor (clone de main d1001e0)
- 16 arquivos movidos, como renomeação no git;
- 38 arquivos no commit;
- todos os links relativos resolvem;
- a segunda execução imprime "nada a mover".

Este arquivo e o script podem ficar no commit como registro.
