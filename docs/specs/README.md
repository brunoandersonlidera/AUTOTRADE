# Especificações

| Spec | Título | Estado |
|---|---|---|
| [SPEC-001](SPEC-001-estrategia-ema-cross.md) | Estratégia EMA Cross | Implementada |
| [SPEC-002](SPEC-002-gestao-de-risco.md) | Gestão de risco | Implementada (com lacunas) |
| [SPEC-003](SPEC-003-ciclo-de-ordens.md) | Ciclo de ordens e recuperação | Proposta — Marco A |
| [SPEC-004](SPEC-004-contratos-de-dados.md) | Contratos de dados | Proposta — Marcos A e B |
| [SPEC-005](SPEC-005-arquitetura-rust.md) | Arquitetura da implementação em Rust | Aprovada |
| [SPEC-006](SPEC-006-web3.md) | Integração Web3 (on-chain) | Proposta — depois da R7 |

SPEC-001 a 004 descrevem comportamento. Os arquivos `robo/*.py` citados nelas são a referência
Python; a implementação nova segue a SPEC-005.

Modelo para nova spec: copie a estrutura de uma existente (Objetivo, Escopo, Requisitos,
Critérios de aceite, Testes, Fora do escopo). Requisitos usam DEVE / NÃO DEVE.
