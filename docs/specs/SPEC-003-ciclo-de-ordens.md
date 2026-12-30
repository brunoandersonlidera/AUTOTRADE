# SPEC-003 — Ciclo de ordens e recuperação de estado incerto

- Estado: **proposta — Marco A** · Skills: `/lidera-trade-ordens`, `/lidera-trade-binance`, `/lidera-trade-conciliacao`
- Implementação: **em Rust** (crates `exchange`, `armazenamento`, `motor`, `binance`; frentes R4–R7). O comportamento atual descrito abaixo é o da referência Python.

## Problema (comportamento atual)
`CorretoraReal.abrir` chama `create_order` a mercado e só grava a posição se receber resposta.
Se a Binance aceitar a ordem e a resposta se perder (timeout, código -1007, queda do processo), a
posição existe na exchange mas não no `estado/`, e o robô não a administra (sem stop, sem saída).

## Objetivo
Garantir, para cada decisão, **no máximo um envio** e **uma contabilização por negócio**,
mesmo com timeout, queda e reinício.

## Estados locais
`PREPARADA → EM_ENVIO → (ABERTA | PARCIAL | PREENCHIDA | CANCELADA | EXPIRADA | REJEITADA | INCERTA)`,
`INCERTA → (ABERTA | PARCIAL | PREENCHIDA | CANCELADA | EXPIRADA | REJEITADA | EM_CONCILIACAO)` (ver R15),
`EM_CONCILIACAO → (ABERTA | PARCIAL | PREENCHIDA | CANCELADA | EXPIRADA | REJEITADA)` (ver R13),
`ABERTA/PARCIAL → (PREENCHIDA | CANCELADA | EXPIRADA)`.

```mermaid
stateDiagram-v2
    [*] --> PREPARADA
    PREPARADA --> EM_ENVIO: persistido antes da rede
    EM_ENVIO --> ABERTA: ACK
    EM_ENVIO --> PREENCHIDA: ACK com fill total
    EM_ENVIO --> PARCIAL: ACK com fill parcial
    EM_ENVIO --> REJEITADA: erro definitivo
    EM_ENVIO --> EXPIRADA: resposta EXPIRED (ex.: mercado sem liquidez)
    EM_ENVIO --> CANCELADA: resposta CANCELED
    EM_ENVIO --> INCERTA: timeout / 5xx / queda
    INCERTA --> ABERTA: achada por clientOrderId
    INCERTA --> PREENCHIDA: achada com fills
    INCERTA --> REJEITADA: achada e mostrada rejeitada pela corretora
    INCERTA --> CANCELADA: achada cancelada
    INCERTA --> EXPIRADA: achada expirada
    INCERTA --> EM_CONCILIACAO: inconclusivo após N consultas
    ABERTA --> PARCIAL
    PARCIAL --> PREENCHIDA
    ABERTA --> CANCELADA
    PARCIAL --> CANCELADA
    ABERTA --> EXPIRADA
    PARCIAL --> EXPIRADA
    EM_CONCILIACAO --> ABERTA: ordem achada depois
    EM_CONCILIACAO --> PREENCHIDA: ordem achada com fills
    EM_CONCILIACAO --> REJEITADA: só por confirmação do operador
    PREENCHIDA --> [*]
    CANCELADA --> [*]
    REJEITADA --> [*]
```

## Requisitos
- R1. Cada decisão DEVE ter `decision_id` único e `clientOrderId` derivado e estável (ccxt: `params={"newClientOrderId": ...}`; conferir na documentação vigente da Binance).
- R2. A intenção, a reserva e o trabalho pendente DEVEM ser gravados na mesma transação (SQLite).
- R3. `EM_ENVIO` DEVE ser persistido antes da chamada de rede.
- R4. NÃO DEVE haver retentativa automática de criação em nenhuma camada (incluindo ccxt).
- R5. Trabalho encontrado em `EM_ENVIO` ou `INCERTA` ao iniciar DEVE ir para reconciliação, nunca reenvio.
- R6. Reconciliação: consultar ordem por `clientOrderId` (GET /api/v3/order), ordens abertas e `myTrades`. Uma consulta negativa isolada não comprova ausência.
- R7. Transições DEVEM ser monotônicas: resposta antiga não reabre ordem terminal; fills tardios são aceitos sem duplicar (chave: conta + símbolo + trade_id).
- R8. Cancelamento solicitado é intenção separada; só a confirmação muda o estado.
- R9. Em cancelamento parcial confirmado, liberar apenas a reserva restante (ex.: reserva 20, fill 0,5 × 10 = 5 → libera 15).
- R10. Taxa em terceiro ativo gera lançamento próprio.
- R11. `fechar` em futuros NÃO DEVE cancelar ordens que o robô não criou (substituir `cancel_all_orders` por cancelamento por id).
- R12. Um único emissor ativo (token de geração); worker antigo não envia.
- R13. `EM_CONCILIACAO` sai para o estado que a exchange mostrar (ABERTA, PARCIAL, PREENCHIDA,
  CANCELADA, EXPIRADA) quando uma consulta posterior **encontrar** a ordem — encontrar é prova.
  A saída para `REJEITADA` (ausência) só acontece por comando auditado do operador, porque
  consultas negativas não provam ausência. Nunca sai para `EM_ENVIO`. Enquanto houver intenção em
  `EM_CONCILIACAO`, o símbolo fica bloqueado para novas entradas. (Decisão do revisor, 30/12/2026.)
- R14. Repetir o mesmo estado é neutro (eventos idempotentes), exceto `PREPARADA` e `EM_ENVIO`,
  que não podem se repetir.
- R15. Resposta ou consulta que **mostra** a ordem `CANCELED` ou `EXPIRED` é prova e leva
  `EM_ENVIO` ou `INCERTA` direto a `CANCELADA` ou `EXPIRADA`, sem passar por `EM_CONCILIACAO`.
  `INCERTA → REJEITADA` só com a corretora mostrando a rejeição; "não encontrada" nunca prova
  rejeição. (Decisão do revisor, 30/12/2026, pedida na entrega R4.D3.)
- R16. Novas **entradas** no símbolo (mesma venue, ambiente, conta e mercado) ficam bloqueadas
  enquanto houver intenção em `EM_ENVIO`, `INCERTA` ou `EM_CONCILIACAO` nele: o resultado da
  ordem anterior é desconhecido e uma nova entrada poderia dobrar a posição. Saídas e stops
  seguem. (Decisão do revisor, 30/12/2026.)

- R17. Uma intenção `PREPARADA` (nada foi à rede) pode ir para `CANCELADA` quando o laço a
  descarta por estar velha (o candle da decisão já passou do prazo configurado). A transição
  libera a reserva inteira e é gravada com motivo. Só vale a partir de `PREPARADA`; depois de
  `EM_ENVIO`, nunca. (Decisão do revisor, 30/12/2026, pedida na entrega R5.D3; implementar na R7.)

## Critérios de aceite (testes com exchange falsa)
1. Timeout após aceite + reinício → 1 envio, 1 posição, reserva preservada até confirmação.
2. Evento repetido → 1 contabilização.
3. Rejeição por filtro (LOT_SIZE, NOTIONAL) → REJEITADA, reserva liberada, nenhum reenvio.
4. Evento de stream antes da resposta REST → estado final correto, sem duplicidade.
5. Compra parcial seguida de cancelamento conserva o executado.

## Fora do escopo
Ativação com dinheiro real; outras exchanges; ordens limitadas (podem vir depois).
