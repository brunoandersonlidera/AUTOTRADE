# Revisão R7b.D3 — Teste da guarda do `liberar`

**Veredito: APROVADO.** A R7b.D2 fica resolvida, e a **R7b está fechada**.

Revisado em main 42a093e, no clone Linux do revisor, sem rede.

```
cargo fmt --all --check                                → ok
cargo clippy --workspace --all-targets -- -D warnings  → 0 avisos
cargo test --workspace --no-fail-fast                  → 426 passed, 0 falhas
```

## Mutações do revisor, de novo
Troquei um estado de cada vez na guarda por `Rejeitada` e rodei os testes de armazenamento.

| Estado tirado da guarda | Resultado |
|---|---|
| `PREPARADA` | pega (1) |
| `EM_ENVIO` | pega (1) |
| `ABERTA` | pega (2) |
| `PARCIAL` | pega (1) |
| `INCERTA` | pega (1) |
| `EM_CONCILIACAO` | pega (1) |

O teste novo percorre os seis estados. Em cada um, ele confere que a liberação é recusada com "sem desfecho" e que nada é gravado: sem liberação, posição igual, orçamento sem devolução e venda manual ainda livre. Só `crates/armazenamento/src/testes.rs` mudou.

## R7b fechada
A R7b fecha com D1 e D3 APROVADO, e a D2 AJUSTAR resolvida pela D3. A próxima é a R8 (futuros).

Continuam com o dono:
- a decisão do stop recusado;
- o valor de `[orcamento]`.

Para a R9, ficam a conferência do peso do `openOrders` na documentação oficial e o runbook com o limite do polling e o risco da recompra manual.
