# ADR 0003 — Reescrita em Rust

- Data: 29/12/2026
- Estado: aceito (decisão do dono do projeto)
- Substitui parcialmente: ADR 0001 (Python + ccxt continua só como referência)

## Contexto

O robô funciona em Python, mas o Marco A exige reescrever o caminho de ordens (intenção durável,
reconciliação, reservas, decimais exatos). O guia Lidera cita Rust + banco transacional como opção
para o núcleo de execução. O dono escolheu reescrever tudo em Rust.

## Decisão

- Implementação nova em Rust, workspace Cargo com crates por responsabilidade (SPEC-005).
- O Python vai para `referencia/python/`, congelado, e gera os arquivos de paridade.
- A correção de ordens (SPEC-003) nasce em Rust; o Python não recebe essa correção.
- Integração com a Binance escrita no projeto (REST + HMAC), sem depender de SDK de terceiros
  para o caminho de ordens, para controlar retentativas e o tratamento de -1007.

## Consequências

- Mais trabalho até ter paridade com o que já existe (R0 a R3 antes do Marco A).
- Ganho principal: tipos e decimais exatos, estados de ordem verificados pelo compilador, um
  binário único. Ganho de velocidade é pequeno para EMA Cross em candle fechado.
- Enquanto o Rust não chega à R7, o Python continua sendo a única forma de rodar paper, e o modo
  real do Python segue com a lacuna da SPEC-003 (não usar).
