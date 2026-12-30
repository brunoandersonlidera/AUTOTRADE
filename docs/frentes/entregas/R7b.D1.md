# R7b.D1 — Leitura contínua dos negócios e alerta de negócio repetido com valores diferentes
Primeiro delta da R7b, a frente decidida na revisão R7.D3 como pré-requisito do modo produção. Este delta cobre:
- a leitura contínua de fills (parte da pendência 5);
- o alerta de negócio repetido com valores diferentes.

A liberação por venda manual (pendência 6b) fica para o D2, que depende desta leitura.

- Commit: 1c454cb
- Arquivos:
  - `crates/armazenamento/src/migracoes.rs`: migração V7, tabela `divergencias_fill`, imutável e sem apagar.
  - `crates/armazenamento/src/lib.rs`:
    - `registrar_fill` grava a divergência quando um negócio repetido chega com valores diferentes;
    - os tipos `ValoresFill` e `DivergenciaFill`;
    - as funções `total_divergencias_fill` e `divergencias_fill_desde`.
  - `crates/armazenamento/src/testes.rs`: 1 teste, e a versão do esquema passa de 6 para 7.
  - `crates/motor/src/reconciliador.rs`:
    - `ler_negocios` e `RelatorioLeitura`;
    - a leitura de um símbolo saiu de `sincronizar_fills` para `ler_simbolo`, que os dois usam.
  - `crates/motor/src/robo.rs`: o ciclo lê os negócios dos símbolos com posição do robô e devolve as divergências do ciclo (campos `negocios` e `divergencias` do `RelatorioCiclo`).
  - `crates/motor/tests/robo.rs`: 6 testes novos e 1 ajustado (ver "Mudança de comportamento").
  - `crates/exchange/src/falsa.rs`: `negocio_manual` (negócio feito fora do robô) e `limitar_negocios` (limite de taxa nos negócios).
  - `crates/cli/src/vivo.rs`: o resumo do ciclo mostra a leitura, as falhas e o ALERTA; 1 teste.

## O que foi feito
### Leitura contínua dos negócios
A cada ciclo, depois da reconciliação, do acompanhamento e do descarte das `PREPARADA` velhas, o robô lê os negócios (`myTrades`) de cada símbolo com posição do robô. A leitura:
- parte do cursor do símbolo, o mesmo de `sincronizar_fills`, com a chave `negocios|venue|ambiente|conta|mercado|símbolo`;
- grava como fill todo negócio da mesma venue, ambiente, conta e mercado, inclusive os de ordens manuais.

| Situação | O que acontece |
|---|---|
| Negócio de ordem manual | É gravado. Não muda a posição do robô (a R7.D4 conta só fills de intenção do robô), mas fica como prova para o D2. |
| Negócio de ordem do robô que só aparece nesta leitura | É gravado e a posição muda no mesmo ciclo, porque ela é lida de novo depois da leitura. |
| Negócio de outra venue ou conta | Não é gravado. |
| Falha numa leitura | O símbolo fica para o próximo ciclo, e a falha aparece no relatório. Os outros símbolos são lidos. |
| Limite de taxa | Interrompe a leitura no ciclo, como na reconciliação. |
| Símbolo sem posição do robô | Não é lido. |

A leitura não cria, não cancela e não muda o estado de nenhuma intenção.

**Custo de peso:**
- um `myTrades` (peso 20) por símbolo com posição, a cada ciclo;
- uma consulta de ordem (peso 4) por ordem nova vista nos negócios, para achar o `clientOrderId`. O cliente guarda o resultado em memória (R6).

Com o padrão de 5 posições e `intervalo_segundos = 60`, a leitura gasta até 100 de peso por minuto, mais as ordens novas. O limite da Binance é 6000.

### Alerta de negócio repetido com valores diferentes
Quando um negócio que já está gravado chega de novo, com a mesma chave (venue, ambiente, conta, mercado, símbolo e id do negócio):
- **vale o gravado.** Fill, razão e posição não mudam;
- se algum valor difere, a diferença vai para `divergencias_fill`. Os valores comparados são client id, lado, quantidade, preço, comissão e ativo da comissão, e quantidade, preço e comissão são comparados como número;
- cada versão recebida é gravada uma vez (`UNIQUE`), e a tabela é imutável (triggers contra `UPDATE` e `DELETE`).

O alerta vale para qualquer caminho que grava fill: reconciliação, acompanhamento, emissão e leitura contínua. O ciclo conta as divergências no início e devolve as novas em `RelatorioCiclo::divergencias`. A CLI imprime:

```
ALERTA: negócio 77 de BTC/USDT repetido com valores diferentes (gravado Venda 0.5 a 100, comissão 0 USDT, ordem web_1; recebido Venda 0.7 a 100, comissão 0 USDT, ordem web_1); vale o gravado
```

### Mudança de comportamento
O teste `saida_sem_desfecho_impede_outra_saida` quebrou com a leitura contínua. Nele, a venda do stop executa na falsa, a resposta se perde e a consulta da ordem falha. Agora a leitura acha o negócio da venda e zera a posição, e por isso a mensagem "saída anterior" não aparece mais. O comportamento novo é o seguro: a venda aconteceu, e não há o que vender de novo.

- O teste antigo agora também falha os negócios (`falhar_negocios(100)`) e continua provando que uma saída sem desfecho impede outra.
- O teste novo `venda_incerta_cujo_negocio_aparece_na_leitura_zera_a_posicao_sem_vender_de_novo` prova o caso novo: 1 fill novo, nenhuma saída e 2 `criar_ordem` no total.

A intenção da venda continua `INCERTA` até a reconciliação achar a ordem. O fill gravado é o mesmo que ela gravaria, e a gravação é idempotente.

## Testes novos
| Teste | Prova |
|---|---|
| `negocio_repetido_com_outros_valores_vira_alerta_e_o_gravado_vale` (armazenamento) | igual como número não gera alerta; cada campo diferente gera; o gravado e o razão não mudam; a tabela é imutável |
| `venda_manual_e_lida_a_cada_ciclo_e_nao_muda_a_posicao_do_robo` | a venda manual é gravada no ciclo seguinte; a posição do robô continua a mesma; nenhuma ordem é criada; o cursor anda |
| `so_le_os_simbolos_com_posicao_do_robo` | sem posição, nenhum `myTrades`; com BTC posicionado e ETH só nos pares, uma leitura por ciclo |
| `negocio_repetido_com_outros_valores_vira_alerta_no_ciclo` | o ciclo devolve a divergência com o gravado e o recebido; o alerta aparece só no ciclo em que surgiu |
| `limite_de_taxa_interrompe_a_leitura_e_outra_falha_nao` | com duas posições, o limite de taxa para no primeiro símbolo (1 chamada); outra falha segue para o segundo (2 chamadas) |
| `venda_incerta_cujo_negocio_aparece_na_leitura_zera_a_posicao_sem_vender_de_novo` | ver "Mudança de comportamento" |
| `negocio_de_outra_venue_ou_conta_nao_e_gravado` | negócios de outra venue ou conta não entram |
| `resumo_mostra_a_leitura_e_alerta_a_divergencia` (CLI) | linhas da leitura, da falha e do ALERTA; um relatório vazio não imprime nada |

## Mutações
Cada mutação foi aplicada sozinha, com os testes do crate afetado, e o original foi restaurado e conferido com `cmp`. **As 31 foram pegas.**

Na primeira rodada, duas não contaram:
- M3 sobreviveu. Faltava conferir o capital do ciclo no teste da venda incerta, e a conferência foi acrescentada;
- C3 não achou o texto, porque o fmt quebrou a linha.

As duas rodaram de novo e foram pegas.

| Id | Mutação | Pega por |
|---|---|---|
| S1 | `registrar_fill` não registra a divergência | negocio_repetido_…_o_gravado_vale |
| S2 | a divergência é registrada sem `commit` | idem |
| S3–S8 | client id, lado, quantidade, preço, comissão ou ativo da comissão fora da comparação (um por mutação) | idem |
| S9 | sem `ON CONFLICT DO NOTHING` (a versão repetida dá erro) | idem |
| S10 | `divergencias_fill_desde` ignora o deslocamento | idem |
| S11 | o gravado lido das colunas do recebido | idem |
| S12 | comparação invertida | idem |
| S13, S14 | sem as triggers contra `UPDATE` e `DELETE` | idem |
| M1 | o ciclo lê uma lista vazia de símbolos | venda_manual_…, negocio_repetido_…_no_ciclo, limite_de_taxa_… |
| M2 | o ciclo lê os pares da config em vez dos símbolos com posição | so_le_…, entrada_incerta_…, maximo_de_posicoes_… e outros |
| M3 | a posição não é relida depois da leitura | venda_incerta_cujo_negocio_aparece_… |
| M4 | o ciclo devolve todas as divergências, não só as novas | negocio_repetido_…_no_ciclo |
| M5 | o ciclo não devolve divergências | idem |
| M6 | o limite de taxa não interrompe a leitura (sem `break`) | limite_de_taxa_… |
| M7, M8 | toda falha interrompe; nenhuma interrompe | idem |
| M9 | `fills_novos` não é somado | limite_de_taxa_…, venda_manual_…, venda_incerta_… |
| M10 | a falha não entra no relatório | limite_de_taxa_… |
| M11, M12 | a leitura não confere a venue; não confere a conta | negocio_de_outra_venue_ou_conta_… |
| C1 | o resumo imprime a leitura sempre | resumo_mostra_a_leitura_… |
| C2 | o resumo não diz que a leitura foi interrompida | idem |
| C3 | a linha de falha perde a mensagem | idem |
| C4 | o ALERTA mostra o recebido no lugar do gravado | idem |

## Saída de fmt, clippy e cargo test
```
cargo fmt --all --check                                → exit 0
cargo clippy --workspace --all-targets -- -D warnings  → Finished, 0 avisos
cargo test --workspace --no-fail-fast                  → 414 passed, 0 falhas
```
Pytest da referência: `10 passed`. `cenarios.py`: 6 testes OK. Nenhuma pasta `autotrade-*` sobra em `%TEMP%`.

## Plano da R7b (proposta do dev, o revisor decide)
- **D1 (este):** leitura contínua dos negócios e alerta de negócio repetido.
- **D2:** `autotrade operador liberar`.
  - O operador libera o orçamento de uma venda manual numa posição do robô.
  - O limite é a quantidade das vendas manuais gravadas por este D1 que ainda não foi liberada.
  - A liberação vai para uma tabela imutável de liberações, com autor, motivo e os fills que a provam.
  - A quantidade liberada também sai da posição do robô. Assim, a venda do robô não pede mais do que existe.
- **Stream (user data stream):** proponho não fazer. Os dois casos já ficam cobertos sem ele:
  - o polling por ciclo cobre as ordens e os negócios do robô (acompanhamento e reconciliação, R7.D2) e os negócios manuais dos símbolos com posição (este delta);
  - o stream exigiria listenKey, renovação e reconexão, e cada um traz novos casos de falha.

**Pergunta ao revisor:** ordens manuais **abertas** (ainda sem negócio) não são lidas. Uma venda manual pendente numa posição do robô só aparece quando executa. Basta isso para a R7b, ou o D2 deve ler `openOrders` dos símbolos com posição e avisar?

## Riscos
- **Leitura falhando sempre.** Um negócio manual não gravado não muda a posição do robô; só atrasa a prova para o D2. A falha aparece no resumo a cada ciclo.
- **Divergência é só alerta.** O robô não corrige nada sozinho, e quem decide é o operador. Hoje a CLI imprime o alerta, mas ele não para o laço.
- **Nenhum teste contra a Binance real nem contra a demo.** Tudo é feito com a `ExchangeFalsa`.

## Como desfazer
`git revert 1c454cb`. A migração V7 só cria uma tabela. Um banco que já passou pela V7 não abre num binário anterior, porque o binário recusa banco de versão mais nova. Para voltar com um banco já migrado, use a cópia anterior do banco.
