---
name: robo-nova-estrategia
description: Adicionar ou alterar uma estratégia ou indicador do robô em Rust, implementando o trait Estrategia, sem olhar o futuro e com testes e paridade quando houver referência.
---
# Nova estratégia ou indicador (Rust)

Pedido do usuário — $ARGUMENTS

Leia `CLAUDE.md`, `docs/architecture/estrategia-ema-cross.md`, `docs/specs/SPEC-001-estrategia-ema-cross.md` e
`docs/specs/SPEC-005-arquitetura-rust.md`. Para indicadores padronizados siga também `/lidera-trade-indicadores`.

## Procedimento
1. Escreva a regra em português simples (quando compra, quando vende, parâmetros) e confirme
   com o usuário se houver ambiguidade.
2. Indicador novo vai no crate `autotrade-indicadores`, em lote e incremental, ausente durante o
   aquecimento. Teste com valores calculados à mão e teste lote == incremental (`proptest`).
3. A estratégia implementa o trait `Estrategia` no crate `autotrade-estrategia` e devolve, por
   candle fechado, `sinal` (+1, −1, 0), `permite_long` e `permite_short`.
4. Parâmetros novos entram em `config/autotrade.toml` com comentário, default e validação.
   Selecione a estratégia por `estrategia.tipo` (padrão `ema_cross`), sem mudar o comportamento atual.
5. Teste de não olhar o futuro: alterar o último candle não muda sinais anteriores.
6. Rode `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
   `cargo test --workspace` e um backtest offline.
7. Atualize a documentação da estratégia e a spec.

## Aceitação
Paridade do EMA Cross inalterada; nova estratégia com teste de valor e de não olhar o futuro.

## Entrega
Arquivos alterados, regra implementada, saída dos testes e ressalvas. Sem recomendação de operar
dinheiro real.
