# SPEC-006 — Integração Web3 (on-chain)

- Estado: **proposta** · Pedido do dono (30/12/2026): "todas as principais redes".
- Começa só depois da R7 (Marco A concluído). Frentes W0–W5 em
  [frentes-rust.md](../frentes/frentes-rust.md).

## Pontos em aberto (decisão do dono)
1. ~~Uso~~ — **decidido em 30/12/2026**: os três usos. (a) ler dados on-chain (preços, liquidez,
   saldos); (b) operar em corretoras descentralizadas (ex.: Uniswap, PancakeSwap); (c) transferir
   fundos entre a Binance e carteira própria, nos dois sentidos.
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

## Transferências Binance ↔ carteira (uso c)
Dois caminhos, com riscos diferentes:
- **Carteira → Binance**: transação on-chain para o endereço de depósito da conta (consultado pela
  API, nunca digitado nem vindo de texto externo). Segue os requisitos de escrita on-chain abaixo.
- **Binance → carteira**: saque pela API da Binance. Exige permissão de saque, que a chave de trade
  **não tem e continua não tendo**.

Regras (propostas, a confirmar pelo dono):
- T1. **Duas chaves separadas**. A chave de trade segue sem saque (regra atual, docs/runbooks/operacao.md).
  O saque usa uma chave própria, só com leitura + saque, sem permissão de trade, restrita por IP
  (a Binance exige IP restrito para habilitar saque), guardada fora do `.env` do robô.
- T2. **Lista de endereços permitidos** ligada na conta Binance (whitelist), cadastrada pelo dono no
  site da Binance. O robô nunca cadastra endereço nem aceita endereço fora da lista local.
- T3. **Limite por valor**: por saque, por dia e total, em configuração; acima disso, recusa.
- T4. **Envio de teste** com valor mínimo para todo endereço novo (ou rede nova) antes do primeiro
  envio normal; o envio normal só depois de o teste aparecer confirmado no destino.
- T5. **Confirmação manual a cada saque/transferência**: o robô prepara a intenção (ativo, rede,
  endereço, valor, taxa) e espera o dono confirmar no terminal. Nada automático por sinal de estratégia.
- T6. **Sem retentativa automática**, como nas ordens: saque com resposta perdida vira `INCERTA` e é
  reconciliado pelo histórico de saques (`withdrawOrderId` próprio e estável) antes de qualquer ação.
- T7. Rede de saque explícita e igual à rede do endereço; nunca escolher rede por padrão.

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
- **R4 (ledger)**: lançamento de transferência entre `venue`s (saída, trânsito, entrada, taxa), para
  o saldo em trânsito não sumir nem contar duas vezes.
- **R2 e R3**: nada muda (indicadores e backtest não dependem da origem do preço).
