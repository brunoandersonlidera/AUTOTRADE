# Status das frentes — reescrita em Rust

Decisão do dono (29/12/2026): reescrever o robô em **Rust**. O código Python vira **referência**
(comportamento e arquivos de paridade), não é mais evoluído. A correção de ordens da SPEC-003 já
nasce em Rust. Arquitetura: [SPEC-005](../../specs/SPEC-005-arquitetura-rust.md) e
[ADR 0003](../adr/0003-reescrita-em-rust.md).

| Frente | Título | Marco | Estado | Revisão |
|---|---|---|---|---|
| F0 | Git e linha de base (Python) | — | **CONCLUÍDA PARCIAL** (git + commit + .venv feitos; resto absorvido pela R0) | — |
| R0 | Reorganizar: Python vira referência, workspace Cargo, arquivos de paridade | base | **APROVADO** (R0.D4 pendente: arquivos com alvo de 6%) | R0.D1, R0.D2, R0.D3 APROVADO |
| R1 | Domínio e configuração | base | **EM REVISÃO** (R1.D1, R1.D2 entregues; R0.D4 entregue) | — |
| R2 | Indicadores e EMA Cross com paridade | base | aguardando R1 | — |
| R3 | Backtest e CLI `backtest` com paridade | base / C | aguardando R2 | — |
| R4 | Exchange falsa, armazenamento SQLite e ciclo de ordens | **A** | aguardando R3 | — |
| R5 | Risco e reserva transacional | **A** | aguardando R4 | — |
| R6 | Adaptador Binance Spot (sem rede nos testes) | **A** | aguardando R5 | — |
| R7 | Motor ao vivo: paper, fills, conciliação, CLI `paper`/`real` | **A** / D | aguardando R6 | — |
| R8 | Futuros USDⓈ-M | — | aguardando R7 | — |
| R9 | Fechamento e documentação | — | aguardando R8 | — |
| G0 | Publicar no GitHub (público, MIT) | — | **EM REVISÃO** — bloqueado: remoto SHA-256 × local SHA-1 (ver entrega G0.D1) | — |

Estados: A FAZER · EM ANDAMENTO · EM REVISÃO · AJUSTAR · APROVADO.
O dev muda para EM ANDAMENTO / EM REVISÃO; só o revisor marca APROVADO ou AJUSTAR.
Detalhe de cada frente: [frentes-rust.md](frentes-rust.md).
