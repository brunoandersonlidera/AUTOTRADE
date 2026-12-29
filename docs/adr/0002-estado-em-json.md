# ADR 0002 — Estado em JSON hoje, banco transacional no Marco A

- Data: 29/12/2026
- Estado: aceito (com substituição prevista)

## Contexto

`corretoras.py` guarda posições em `estado/<modo>_<mercado>.json`, gravando em `.tmp` e trocando o
arquivo (troca atômica). Isso basta para retomar após reinício, mas não registra a intenção antes
do envio, não tem reserva de orçamento nem garante um único emissor.

## Decisão

Manter o JSON para paper e demo até o Marco A. No Marco A, introduzir **SQLite** (arquivo local,
transações, sem servidor) com tabelas de intenção, tentativa de envio, ordem, fill, reserva e
lançamento contábil. PostgreSQL fica como opção quando houver mais de um processo.

## Consequências

- Até o Marco A, o modo real tem a lacuna descrita na SPEC-003.
- A migração precisa importar posições existentes do JSON sem perdê-las.
