# Documentação — Lidera Auto Trade

| Documento | Para que serve |
|---|---|
| [arquitetura.md](arquitetura.md) | Componentes, diagrama de sequência, estados da posição, arquitetura-alvo |
| [fluxogramas.md](fluxogramas.md) | Fluxogramas do ciclo ao vivo, decisão de entrada, backtest e modo real |
| [estrategia-ema-cross.md](estrategia-ema-cross.md) | Regras e parâmetros da estratégia atual |
| [risco.md](risco.md) | Regras de risco, fórmula de tamanho e exemplo |
| [operacao.md](operacao.md) | Como rodar, arquivos gerados, chaves, incidentes |
| [roadmap.md](roadmap.md) | Marcos A a D e critérios de aceite |
| [adr/0001-python-ccxt.md](adr/0001-python-ccxt.md) | Por que Python + ccxt |
| [adr/0002-estado-em-json.md](adr/0002-estado-em-json.md) | Estado em JSON hoje, banco no Marco A |
| [adr/0003-reescrita-em-rust.md](adr/0003-reescrita-em-rust.md) | Reescrita em Rust; Python vira referência |
| [frentes/STATUS.md](frentes/STATUS.md) | Status das frentes R0–R9 (dev e revisor) |
| [lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md](lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md) | Guia de engenharia do pacote Lidera |
| [lidera-auto-trade/RETOMADA.md](lidera-auto-trade/RETOMADA.md) | Diário de retomada: estado, evidências e pendências |

Especificações em [../specs/](../specs/):

- [SPEC-001 — Estratégia EMA Cross](../specs/SPEC-001-estrategia-ema-cross.md) (implementada)
- [SPEC-002 — Gestão de risco](../specs/SPEC-002-gestao-de-risco.md) (implementada)
- [SPEC-003 — Ciclo de ordens e recuperação](../specs/SPEC-003-ciclo-de-ordens.md) (proposta, Marco A)
- [SPEC-004 — Contratos de dados](../specs/SPEC-004-contratos-de-dados.md) (proposta)
- [SPEC-005 — Arquitetura Rust](../specs/SPEC-005-arquitetura-rust.md) (aprovada)

As SPEC-001 a 004 descrevem comportamento e valem para o Rust; onde citam arquivos `robo/*.py`,
isso é a referência Python.

Os diagramas usam **Mermaid**, que o GitHub e o VS Code (extensão Markdown Preview Mermaid
Support) mostram como figura.
