# Status das frentes — reescrita em Rust

Decisão do dono (29/12/2026): reescrever o robô em **Rust**. O código Python vira **referência**
(comportamento e arquivos de paridade), não é mais evoluído. A correção de ordens da SPEC-003 já
nasce em Rust. Arquitetura: [SPEC-005](../specs/SPEC-005-arquitetura-rust.md) e
[ADR 0003](../decisions/0003-reescrita-em-rust.md).

| Frente | Título | Marco | Estado | Revisão |
|---|---|---|---|---|
| F0 | Git e linha de base (Python) | — | **CONCLUÍDA PARCIAL** (git + commit + .venv feitos; resto absorvido pela R0) | — |
| R0 | Reorganizar: Python vira referência, workspace Cargo, arquivos de paridade | base | **APROVADO** | R0.D1–R0.D4 APROVADO |
| R1 | Domínio e configuração | base | **APROVADO** | R1.D1, R1.D2 APROVADO |
| R2 | Indicadores e EMA Cross com paridade | base | **APROVADO** | R2.D1 APROVADO · R2.D2 AJUSTAR → R2.D3 APROVADO |
| R3 | Backtest e CLI `backtest` com paridade | base / C | **APROVADO** | R3.D1 AJUSTAR → R3.D4 APROVADO · R3.D2, R3.D3 APROVADO |
| R4 | Exchange falsa, armazenamento SQLite e ciclo de ordens | **A** | **APROVADO** | R4.D1–R4.D3 APROVADO · R4.D4 AJUSTAR → R4.D5 APROVADO |
| R5 | Risco e reserva transacional | **A** | **APROVADO** | R5.D1, R5.D3 APROVADO · R5.D2/R5.D4 AJUSTAR → R5.D5 APROVADO |
| R6 | Adaptador Binance Spot (sem rede nos testes) | **A** | **APROVADO** | R6.D1, R6.D2, R6.D3 APROVADO (pendência p/ R7: stream de dados do usuário antes do REST) |
| R7 | Motor ao vivo: paper, fills, conciliação, CLI `paper`/`real` | **A** / D | **APROVADO** | R7.D1, R7.D2, R7.D4 APROVADO · R7.D3 AJUSTAR → R7.D5 APROVADO · decisão do stop recusado e valor do orçamento: **com o dono** |
| R7b | Leitura contínua de ordens e fills, liberação por venda manual, alerta de negócio repetido | **A** | **APROVADO** | R7b.D1 APROVADO · R7b.D2 AJUSTAR → R7b.D3 APROVADO · stream fora da R7b |
| R8 | Futuros USDⓈ-M | — | **EM REVISÃO** | R8.D1 APROVADO · R8.D2 EM REVISÃO ([entrega](entregas/R8.D2.md)) · ordem decidida: D2 domínio/armazenamento + falsa de futuros · D3 motor · D4 adaptador USDⓈ-M · D5 CLI/paper/importação/`--perfil-ao-vivo` · valores de `[futuros.risco]`, `[futuros.orcamento]` e teto de alavancagem: **com o dono** |
| R9 | Fechamento e documentação | — | aguardando R8 | — |
| W0–W6 | Web3: leitura, operação on-chain e transferências (SPEC-006, proposta) | — | aguardando R7; uso decidido, falta confirmar redes e regras de transferência | — |
| G0 | Publicar no GitHub (público, MIT) | — | **APROVADO** (publicado em main bffdc7e, origin HTTPS) | G0.D1 APROVADO |
| D1 | Reorganizar `docs/` (architecture, decisions, specs, runbooks, roteiros, security, privacy, evidence, research, inputs, ux) | — | **APROVADO** | D1 APROVADO ([pedido](revisoes/PEDIDO-D1-estrutura-docs.md)) |

Estados: A FAZER · EM ANDAMENTO · EM REVISÃO · AJUSTAR · APROVADO.
O dev muda para EM ANDAMENTO / EM REVISÃO; só o revisor marca APROVADO ou AJUSTAR.
Detalhe de cada frente: [frentes-rust.md](frentes-rust.md).
