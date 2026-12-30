# Frentes da reescrita em Rust

Regras comuns a todas as frentes:
- Toolchain estável (Rust 1.101 em 29/12/2026), edição 2024. Cada delta termina com
  `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings` e
  `cargo test --workspace` verdes, e a saída resumida vai na entrega.
- **Dinheiro, preço e quantidade de ordens em `rust_decimal::Decimal`.** Indicadores podem usar
  `f64` (são análise, não contabilidade); a conversão para `Decimal` acontece no risco.
- Nenhum teste abre rede. Binance só via `ExchangeFalsa` ou servidor HTTP falso (`wiremock`).
- Sem `unwrap()`/`expect()` fora de testes no caminho de ordens; erros com `thiserror`.
- Nenhuma retentativa automática de criação ou cancelamento de ordem, em nenhuma camada.
- Os defaults de risco e as travas do modo real são os mesmos do Python (SPEC-002).

---

## R0 — Reorganizar e preparar o workspace

- **R0.D1** — `git mv` do Python para `referencia/python/` (`main.py`, `config.yaml`,
  `requirements.txt`, `robo/`, `tests/`). Ajustar só o necessário para
  `python -m pytest` continuar verde rodando de `referencia/python/`. `git rm` dos arquivos
  `docs/frentes/F0..F5-*.md` substituídos. Adicionar `target/` ao `.gitignore`.
- **R0.D2** — Instalar Rust estável com `rustup` (anotar versão). Criar `rust-toolchain.toml`
  (`channel = "stable"`, componentes `rustfmt`, `clippy`), `Cargo.toml` de workspace com os crates
  vazios da SPEC-005 e dependências em `[workspace.dependencies]`. `cargo test` verde.
- **R0.D3** — `referencia/python/gerar_paridade.py`: gera candles sintéticos determinísticos
  (semente fixa; tendência de alta, baixa e lateral; ao menos 600 candles) e grava em
  `testdata/paridade/`: `candles.csv`, `sinais_ema_9_21.csv`, `sinais_ema_9_21_filtro200.csv`
  (ts, ema_rapida, ema_lenta, sinal, permite_long, permite_short), e
  `backtest_spot.json` / `backtest_futuros.json` (resumo + lista de operações). Arquivos
  versionados no git.

**Aceite**: pytest da referência verde; `cargo test` verde; `testdata/paridade/` gerado e
reproduzível (rodar duas vezes dá arquivos idênticos).

## R1 — Domínio e configuração

- **R1.D1** — Crate `autotrade-dominio`: `Simbolo`, `Mercado` (Spot/Futuros), `Lado`,
  `Candle` (com `aberto_em`, `fechado_em`, flag `fechado`), `Sinal`, `Posicao`, `Intencao`,
  `EstadoOrdem` com **tabela de transições permitidas** e função que rejeita transição inválida
  (SPEC-003). Testes de todas as transições válidas e de pelo menos 5 inválidas.
- **R1.D2** — Config em `config/autotrade.toml` (mesmos campos e defaults do `config.yaml`),
  `serde` + validações iguais a `robo/config.py` (EMA rápida < lenta, stop > 0, alavancagem 1–125,
  mercado válido). Chaves lidas só de variáveis de ambiente / `.env`, nunca do TOML; tipo das
  chaves não implementa `Debug`/`Display` com o valor.

**Aceite**: testes de validação espelham os do Python; `cargo test` verde.

## R2 — Indicadores e EMA Cross com paridade

- **R2.D1** — Crate `autotrade-indicadores`: EMA (`alpha = 2/(n+1)`, semente no primeiro valor,
  ausente antes de `n` valores — igual a `ewm(span=n, adjust=False, min_periods=n)`) e SMA, em lote
  e incremental. Teste da skill: SMA(3) de 1,2,3,4 → ausente, ausente, 2, 3; mudar o 4º não muda o 3º.
  Teste: lote == incremental.
- **R2.D2** — Crate `autotrade-estrategia`: trait `Estrategia` e `EmaCross` (com filtro opcional).
  Teste de paridade com `testdata/paridade/sinais_*.csv`: sinais idênticos; EMAs com erro
  absoluto < 1e-9. Teste: alterar o último candle não muda sinais anteriores.

**Aceite**: paridade exata de sinais nos dois arquivos.

## R3 — Backtest e CLI

- **R3.D1** — Crate `autotrade-backtest` com as regras de `robo/backtest.py` (execução na abertura
  seguinte, stop antes de alvo, gap, taxas e slippage na entrada e saída, spot só comprado, futuros
  viram a mão). Métricas: retorno, buy & hold, operações, acerto, fator de lucro, drawdown, taxas.
- **R3.D1 (testes obrigatórios)** — com candles montados à mão: stop e alvo tocados no mesmo
  candle (vence o stop) e alvo executado no gap (`max(abertura, alvo)` no long). Os dados de
  paridade não têm esses casos (revisão R0.D4).
- **R3.D2** — Paridade com `backtest_*.json`: mesmas operações (ts, lado, motivo) e métricas com
  diferença < 0,01 ponto percentual.
- **R3.D3** — Binário `autotrade` (`clap`): `autotrade backtest --csv arquivo.csv` e
  `--mercado`, `--timeframe`; grava `logs/backtest_resultado.csv`.

**Aceite**: paridade; comando roda offline com `testdata/paridade/candles.csv`.

## R4 — Exchange falsa, SQLite e ciclo de ordens (Marco A, núcleo)

Spec: SPEC-003. Skill: `/lidera-trade-ordens`.
- **R4.D1** — Crate `autotrade-exchange`: trait `Exchange` (dados de mercado, `criar_ordem` com
  `client_order_id`, `consultar_ordem_por_client_id`, `ordens_abertas`, `negocios`, `saldos`,
  `cancelar_ordem`) e `ExchangeFalsa` programável: aceitar e depois devolver timeout, rejeitar por
  filtro, aceitar com fill parcial, contar chamadas.
- **R4.D2** — Crate `autotrade-armazenamento` (`rusqlite`, WAL, migrações versionadas): tabelas
  `intencoes`, `tentativas_envio`, `ordens`, `fills`, `reservas`, `lancamentos`, `cursores`.
  Decimais como TEXT. Transições validadas pelo domínio. **Previsão Web3 (SPEC-006)**: colunas
  genéricas `venue` (corretora ou rede), `conta` e `id_externo` (texto) na chave de deduplicação,
  sem nomes da Binance; `client_order_id` é um tipo de `id_externo`.
- **R4.D3** — Emissor: `decision_id` determinístico (ambiente + conta + mercado + símbolo + ts do
  candle + lado) e `client_order_id` derivado (conferir na doc oficial da Binance o formato aceito e
  anotar a data). Grava `EM_ENVIO` antes da rede; timeout → `INCERTA`; nunca reenvia.
- **R4.D4** — Reconciliador: no início e a cada ciclo, intenções `EM_ENVIO`/`INCERTA` consultam por
  client id; ausência só após N consultas espaçadas; inconclusivo → `EM_CONCILIACAO` e símbolo
  bloqueado.

**Aceite**: teste "aceita + timeout + reinício (novo processo/nova conexão SQLite) = 1 chamada a
`criar_ordem` e 1 posição"; evento repetido = 1 contabilização; rejeição por filtro = 0 reenvio.

## R5 — Risco e reserva transacional

Skill: `/lidera-trade-risco`. Spec: SPEC-002.
- **R5.D1** — Crate `autotrade-risco`: tamanho de posição, stop, alvo (paridade com
  `robo/risco.py`), limites de posições e perda diária. Orçamento e limites indexados por `venue`
  (previsão Web3, SPEC-006).
- **R5.D2** — Reserva na mesma transação da intenção (`BEGIN IMMEDIATE`); liberação em rejeição,
  conversão em preenchimento, liberação parcial em cancelamento.
- **R5.D3** — Teste de concorrência real: duas threads pedem 60 com orçamento 100 → uma reserva só
  (rodar 20 vezes). Queda entre reserva e envio → reserva preservada e reconciliada.

## R6 — Adaptador Binance Spot

Skill: `/lidera-trade-binance`. **Nenhuma chamada real**; testes com `wiremock`.
- **R6.D1** — Dados públicos: klines (descartar candle aberto), exchangeInfo com filtros
  (PRICE_FILTER, LOT_SIZE, MARKET_LOT_SIZE, NOTIONAL/MIN_NOTIONAL), seleção de pares `auto`.
- **R6.D2** — Assinatura HMAC-SHA256, `recvWindow`, relógio do servidor, `newClientOrderId`.
  Erros: -1007 e 5xx → resultado desconhecido (INCERTA); 429 suspende, 418 respeita bloqueio e
  `Retry-After`. Hosts por ambiente (produção, testnet/demo) em config; padrão = demo.
- **R6.D3** — Quantização por filtro com `Decimal`, sem aumentar exposição; filtro desconhecido
  relevante bloqueia. Testes: resposta perdida após aceite, rejeição por filtro, stream antes do REST
  (se o stream for implementado aqui; senão registrar como pendência da R7).

Consultar a documentação oficial vigente (developers.binance.com) e anotar a data no código.

## R7 — Motor ao vivo e conciliação

Skill: `/lidera-trade-conciliacao`.
- **R7.D1** — Laço do robô (igual a `robo/robo.py`): stops a cada ciclo, perda diária, candle novo,
  sinal, entrada; reconciliador antes das decisões. Corretora paper sobre a mesma interface.
- **R7.D2** — Fills com chave conta + símbolo + trade_id; taxa em terceiro ativo como lançamento
  próprio; cancelamento parcial libera só o restante (20 → débito 5 → libera 15).
- **R7.D3** — CLI `autotrade paper` e `autotrade real` com as **mesmas travas** do Python
  (`testnet = true` por padrão; dinheiro real exige `testnet = false`, `--confirmo-dinheiro-real` e
  digitar `OPERAR`). Teste: modo real bloqueado sem flag. O dev **não** executa `real`.
- **R7.D4** — Importar posições de `estado/*.json` do Python, se existirem, sem perda.

## R8 — Futuros USDⓈ-M

Perfil separado, sem herdar parâmetros do spot: margem isolada, alavancagem 2x, `reduceOnly`,
STOP_MARKET com id próprio e cancelamento **só por id** (não cancelar ordens manuais), preço de
marcação, funding registrado. Testes com servidor falso.

## R9 — Fechamento

- Atualizar README, CLAUDE.md, docs, specs e RETOMADA para o estado real.
- No computador local: `cargo test --workspace`, `autotrade backtest --csv`, `autotrade paper`
  por ~5 minutos com logs (sem dados privados).
- Sem afirmação de aptidão para dinheiro real.

---

# Frentes Web3 (propostas, depois da R7) — SPEC-006

Só começam depois da R7 aprovada. Uso decidido pelo dono em 30/12/2026: ler dados, operar em
corretoras descentralizadas e transferir entre a Binance e carteira própria. Falta confirmar a
lista de redes e as regras de transferência (SPEC-006 T1–T7). A ordem abaixo é a proposta; pode mudar com a resposta.

- **W0 — Decisão e base**: confirmar uso e redes; crate `autotrade-onchain` com tipos (`Cadeia`,
  `Endereco`, `Token`, `Montante` em 256 bits, `TxId`) e trait `Rede`; conferir versões de `alloy`,
  `solana-*` e `ruint`.
- **W1 — Leitura EVM**: saldos, preços de pools e eventos em Ethereum, BNB Chain, Arbitrum, Base,
  Polygon, Optimism e Avalanche C-Chain (mesmo código, parâmetros por rede). Testes com `anvil` e respostas gravadas.
- **W2 — Leitura Solana**: saldos SPL e preços de pools; testes com `solana-test-validator`.
- **W3 — Carteira e assinatura**: crate `autotrade-carteira` isolado, chave fora do motor, limites
  de valor, lista fechada de contratos (SPEC-006 R1–R4).
- **W4 — Escrita EVM em testnet**: swap/transferência
  com intenção durável, nonce controlado, simulação antes do envio, reconciliação por hash.
- **W5 — Escrita Solana em testnet**: idem para Solana.
- **W6 — Transferências Binance ↔ carteira** (testnet/valores mínimos): depósito pela carteira para o
  endereço consultado na API; saque com chave própria só de saque, lista de endereços, limites,
  envio de teste, confirmação manual e reconciliação por `withdrawOrderId` (SPEC-006 T1–T7).

Ativação com fundos reais fica fora destas frentes, como no restante do projeto.
