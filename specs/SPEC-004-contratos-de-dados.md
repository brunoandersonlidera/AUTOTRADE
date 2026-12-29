# SPEC-004 — Contratos de dados

- Estado: proposta · Origem: guia Lidera, seção 3 · Marcos A e B

## Regras gerais
- Decimais exatos (`decimal.Decimal` em Python, `NUMERIC` ou inteiros escalados no banco); em JSON, strings decimais com unidade explícita.
- Tempos em UTC, preservando a precisão da fonte e o instante de disponibilidade.
- Chave de deduplicação inclui ambiente, organização, conta, corretora e produto. IDs da exchange não são globais.
- Uma nova tentativa de transporte não cria nova decisão.

## Contratos

| Contrato | Campos mínimos | Uso |
|---|---|---|
| MarketEvent | venue, product, instrument, source_id, event_at, received_at, available_at, sequence, payload_version | Marco B |
| Signal | id, source, strategy_version, instrument, as_of, expires_at, direction, evidence, feature_snapshot | Marco B |
| ModelOutput | model_version, horizon, as_of, valid_until, abstain, score, reason_codes | Marco C |
| Intent | decision_id, tenant, account, environment, venue, product, instrument, side, order_type, qty_unit, qty, limit_price, policy_version | Marco A |
| RiskDecision | intent_id, verdict, reason_codes, reservation_id, inputs_hash, evaluated_at | Marco A |
| Fill | venue, account, product, symbol, order_id, trade_id, qty, price, commission, commission_asset, time | Marco A |
| JournalEntry | source_id, asset, signed_amount, account, recorded_at, reversal_of | Marco A |

## Diagrama de entidades (proposto)

```mermaid
erDiagram
    INTENT ||--o| RISK_DECISION : avaliada_por
    RISK_DECISION ||--o| RESERVATION : cria
    INTENT ||--o{ SEND_ATTEMPT : tentativas
    INTENT ||--o| ORDER : gera
    ORDER ||--o{ FILL : executa
    FILL ||--|{ JOURNAL_ENTRY : lanca
    SIGNAL }o--|| INTENT : origina
    MARKET_EVENT }o--o{ SIGNAL : alimenta

    INTENT {
        string decision_id PK
        string environment
        string account
        string instrument
        string side
        decimal qty
        string policy_version
        string state
    }
    ORDER {
        string client_order_id PK
        string exchange_order_id
        string state
    }
    FILL {
        string trade_id PK
        decimal qty
        decimal price
        decimal commission
        string commission_asset
    }
    JOURNAL_ENTRY {
        string source_id
        string asset
        decimal signed_amount
        string reversal_of
    }
```

## Relação com o código atual
`Posicao` em `corretoras.py` (simbolo, lado, qtd, entrada, stop, alvo, aberta_em) é o único
contrato persistido hoje. A migração DEVE converter posições existentes do JSON sem perdê-las.
