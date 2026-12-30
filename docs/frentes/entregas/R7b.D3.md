# R7b.D3 — Ajuste da R7b.D2: a guarda do `liberar` testada nos seis estados sem desfecho
Este é o ajuste pedido na revisão R7b.D2 (AJUSTAR, só testes). O código de produção não mudou.

- Commit: 1107b37
- Arquivo: `crates/armazenamento/src/testes.rs`, com 1 teste novo.

## O que o revisor pediu
A guarda de `liberar_venda_manual` recusa a liberação quando há saída do robô sem desfecho no símbolo, em seis estados. Só o `ABERTA` estava testado. A mutação que tira qualquer um dos outros cinco da guarda sobrevivia.

O risco mora nos estados `EM_ENVIO`, `INCERTA` e `EM_CONCILIACAO`. Nesses estados, a venda do robô pode ter executado sem que ele saiba. Se a liberação passar e a venda aparecer depois, a mesma quantidade sai duas vezes da posição, e o orçamento volta duas vezes.

## O que foi feito
O teste `liberacao_e_recusada_com_saida_do_robo_em_cada_estado_sem_desfecho` percorre os seis estados. Cada estado roda num banco novo, montado assim:
- uma posição do robô de 2 BTC, com orçamento de 60;
- uma venda manual livre de 0,5, feita depois da abertura;
- uma saída do robô no símbolo, levada até o estado pelo caminho normal da máquina de estados.

| Estado | Caminho |
|---|---|
| `PREPARADA` | só gravada |
| `EM_ENVIO` | `iniciar_envio` |
| `ABERTA` | `EM_ENVIO` → `ABERTA` |
| `PARCIAL` | `EM_ENVIO` → `ABERTA` → `PARCIAL` |
| `INCERTA` | `EM_ENVIO` → `INCERTA` |
| `EM_CONCILIACAO` | `EM_ENVIO` → `INCERTA` → `EM_CONCILIACAO` |

Em cada estado, o teste confere:
- que a intenção está mesmo no estado;
- que `liberar` recusa com `LiberacaoRecusada` e a mensagem tem "sem desfecho";
- que nada foi gravado: não há liberação, a posição continua 2, o orçamento devolvido continua 0 e a venda manual continua livre (0,5).

## Mutações
São as seis do revisor: um estado de cada vez trocado por `Rejeitada` na guarda, com os testes de armazenamento, motor e CLI. O original foi restaurado e conferido com `cmp`. **As seis foram pegas.**

| Estado tirado da guarda | Pega por |
|---|---|
| `PREPARADA` | liberacao_e_recusada_com_saida_do_robo_em_cada_estado_sem_desfecho |
| `EM_ENVIO` | idem |
| `ABERTA` | idem e liberacao_recusada_nao_grava_nada |
| `PARCIAL` | liberacao_e_recusada_com_saida_do_robo_em_cada_estado_sem_desfecho |
| `INCERTA` | idem |
| `EM_CONCILIACAO` | idem |

## Saída de fmt, clippy e cargo test
```
cargo fmt --all --check                                → exit 0
cargo clippy --workspace --all-targets -- -D warnings  → Finished, 0 avisos
cargo test --workspace --no-fail-fast                  → 426 passed, 0 falhas
```
Pytest da referência: `10 passed`. `cenarios.py`: 6 testes OK. Nenhuma pasta `autotrade-*` sobra em `%TEMP%`.

## Notas da revisão anotadas para a R9
- O peso do `openOrders` (6, pelo comentário da R6.D3) deve ser conferido na documentação oficial pelo dono ou pelo revisor.
- O risco da recompra manual vai para o runbook.

## Riscos
Nenhum novo, porque o delta só acrescenta um teste.

## Como desfazer
`git revert 1107b37`.
