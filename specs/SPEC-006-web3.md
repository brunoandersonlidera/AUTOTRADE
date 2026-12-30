# SPEC-006 — Integração Web3 (on-chain)

- Estado: **proposta** · Pedido do dono (30/12/2026): "todas as principais redes".
- Começa só depois da R7 (Marco A concluído). Frentes W0–W5 em
  [frentes-rust.md](../docs/frentes/frentes-rust.md).

## Pontos em aberto (decisão do dono)
1. **Uso**: (a) só ler dados on-chain (preços, liquidez, grandes carteiras); (b) operar em
   corretoras descentralizadas (ex.: Uniswap, PancakeSwap); (c) consultar saldos e transferir entre
   a Binance e carteira própria. Pode ser mais de um.
2. **Lista de redes** que contam como "principais". Proposta inicial: Ethereum, BNB Chain,
   Arbitrum, Base, Polygon, Optimism, Avalanche C-Chain (todas compatíveis com EVM) e Solana.
3. **Provedores de RPC** (nós próprios ou serviços pagos) e orçamento de chamadas.

## Ordem proposta (sugestão do coordenador, ainda não confirmada)
1. Leitura antes de operação. 2. Redes EVM primeiro (um só código para todas), Solana depois.
3. Operação só em conta/carteira de teste (testnets) até a homologação (Marco D).

## Arquitetura
Crates novos, sem mudar os existentes:

```
crates/
  onchain/        autotrade-onchain        trait Rede, tipos Cadeia, Endereco, Token, Montante, TxId
  evm/            autotrade-evm            adaptador EVM com alloy (todas as redes EVM)
  solana/         autotrade-solana         adaptador Solana com o cliente oficial em Rust
  carteira/       autotrade-carteira       assinatura isolada (chave fora do motor e do log)
```

```mermaid
flowchart LR
    MOT[motor] --> RIS[risco]
    MOT --> EXC[exchange · CEX]
    MOT --> ONC[onchain · trait Rede]
    EVM[evm · alloy] --> ONC
    SOL[solana] --> ONC
    ONC --> CAR[carteira · assina]
    MOT --> ARM[armazenamento]
```

Bibliotecas (versões estáveis no crates.io em 30/12/2026, conferir de novo na W0): `alloy` 2.10
(EVM), `solana-client`/`solana-rpc-client` 4.5 e `solana-sdk` 5.0 (Solana), `ruint` 1.21 para
inteiros de 256 bits.

## Diferenças em relação à corretora centralizada
| Tema | CEX (Binance) | On-chain |
|---|---|---|
| Identificador da ordem | `clientOrderId` | hash da transação + nonce (EVM) / assinatura (Solana) |
| "Resultado desconhecido" | timeout, -1007 | transação enviada sem recibo; pode ficar pendente, ser substituída ou cair por reorg |
| Confirmação | resposta e stream | número de confirmações / finalidade por rede |
| Custos | taxa da corretora | gás na moeda nativa (lançamento próprio no ledger), slippage do pool |
| Reverter | cancelar ordem aberta | não há volta depois de confirmada |
| Chave | API sem saque | **chave da carteira dá acesso total aos fundos** |

Os estados da SPEC-003 continuam valendo: `EM_ENVIO` = transação assinada e gravada antes do
broadcast; `INCERTA` = enviada sem recibo; reconciliação por hash/nonce; nunca reenviar com
outro nonce sem antes provar que o anterior não entrou.

## Requisitos de segurança (obrigatórios antes de qualquer escrita on-chain)
- R1. Chave em cofre ou carteira dedicada com saldo limitado; nunca em `.env` de produção, log ou prompt.
- R2. Lista fechada de contratos e tokens permitidos por rede (endereços verificados); nada vindo de texto externo.
- R3. Limites por transação, por dia e de slippage máximo; simulação (`eth_call`/simulate) antes de enviar.
- R4. Aprovações de token (`approve`) com valor exato, nunca ilimitado; revogação documentada.
- R5. Montantes em inteiros de 256 bits nas unidades do token; conversão para `Decimal` só para risco
  e relatório (o `rust_decimal` tem ~28 dígitos, o que não cobre todo `uint256`).
- R6. Testes sem rede real: nós locais (anvil para EVM, solana-test-validator) e testnets.

## O que já precisa ser previsto antes (para não refazer)
- **R4 (domínio/armazenamento)**: chave de deduplicação e tabelas com `venue` (corretora ou rede),
  `conta` e `id_externo` como texto genérico, em vez de campos com nome da Binance.
  `client_order_id` continua, mas como um tipo de `id_externo`.
- **R4 (ledger)**: ativo da taxa pode ser diferente do ativo negociado (já previsto para BNB);
  gás entra pelo mesmo caminho.
- **R5 (risco)**: orçamento e limites por `venue`, para somar exposição entre Binance e carteiras.
- **R2 e R3**: nada muda (indicadores e backtest não dependem da origem do preço).
