# R7b.D2 — Liberação de venda manual, alerta de ordem manual aberta e filtros de ambiente e mercado
Segundo e último delta da R7b, conforme o plano aprovado na revisão R7b.D1. Ele traz:
- **`autotrade operador liberar`:** o operador libera, numa posição do robô, a parte que foi vendida fora dele;
- **alerta de ordem manual aberta:** o pedido 2 da revisão;
- **testes dos filtros de ambiente e mercado:** o pedido 1 da revisão, para as mutações X1 e X2.

- Commit: 2b9efc6
- Arquivos:
  - `crates/exchange/src/tipos.rs`, `lib.rs`:
    - o tipo `OrdemAbertaConta`;
    - o método `Exchange::ordens_abertas_da_conta`, que por padrão usa `ordens_abertas`.
  - `crates/exchange/src/falsa.rs`:
    - `ordem_manual_aberta`, `fechar_ordem_manual`, `falhar_ordens_abertas`, `limitar_ordens_abertas` e `negocio_manual_no_mercado`;
    - 1 teste.
  - `crates/binance/src/ordens.rs`, `adaptador.rs`: `ordens_abertas_da_conta` lê o `openOrders` com qualquer tipo de ordem e traz o preço.
  - `crates/binance/tests/adaptador.rs`: 1 teste.
  - `crates/armazenamento/src/migracoes.rs`: migração V8, com as tabelas `liberacoes` e `liberacao_fills`. As duas são imutáveis e não aceitam exclusão.
  - `crates/armazenamento/src/lib.rs`:
    - `liberar_venda_manual`, `vendas_manuais_livres`, `liberacoes` e `contas_com_intencoes`;
    - a posição desconta o que foi liberado;
    - o laço de devolução do orçamento saiu para `devolver_quantidade`, usado pela saída do robô e pela liberação.
  - `crates/armazenamento/src/testes.rs`: 5 testes.
  - `crates/motor/src/reconciliador.rs`: a leitura de cada símbolo traz as ordens abertas fora do robô (`RelatorioLeitura::ordens_manuais`), e a falha de cada leitura é anotada à parte.
  - `crates/motor/src/robo.rs`: `RelatorioCiclo::vendas_manuais`, com as vendas manuais ainda não liberadas nos símbolos com posição.
  - `crates/motor/tests/robo.rs`: 3 testes novos e 1 ampliado.
  - `crates/cli/src/main.rs`, `vivo.rs`:
    - os comandos `operador vendas-manuais` e `operador liberar`;
    - os avisos novos no resumo do ciclo.
  - `crates/cli/tests/vivo.rs`: 1 teste do binário; o teste do resumo foi ampliado.

## O que a revisão pediu
### 1. Testes de X1 e X2
O teste `negocio_de_outra_venue_conta_ambiente_ou_mercado_nao_e_gravado` foi ampliado com dois negócios novos:
- um negócio de outro ambiente (`definir_ambiente(Producao)`);
- um de outro mercado (`negocio_manual_no_mercado(…, Futuros)`).

Nenhum dos dois é gravado. As mutações X1 e X2 do revisor agora são pegas (ver a tabela de mutações).

### 2. Ordens manuais abertas: ler e avisar
A cada ciclo, junto com os negócios, o robô lê as ordens vivas da conta em cada símbolo com posição do robô. Uma ordem cujo client id não é de intenção do robô vira ALERTA:

```
ALERTA: ordem aberta fora do robô em BTC/USDT: Venda LIMIT 0.4 a 120 (ordem web_9); ela bloqueia saldo e pode fazer a venda do robô ser recusada; o robô não mexe nela
```

- **Quantidade:** a mostrada é a que ainda está aberta (`qtd − qtd_executada`). Uma ordem sem preço aparece "a mercado".
- **Repetição:** o alerta se repete a cada ciclo enquanto a ordem existir. Nada é gravado.
- **O robô não mexe na ordem:** não cancela, não cria ordem e não muda estado (o teste confere as chamadas de criar e cancelar).
- **Ordens vivas do robô não viram alerta**, por exemplo a venda do stop `PARCIAL`.
- **Falhas:**
  - a falha nos negócios e a falha nas ordens abertas são anotadas separadas ("negócios: …" ou "ordens abertas: …");
  - uma falha nos negócios não impede ler as ordens abertas do mesmo símbolo;
  - só o limite de taxa interrompe a leitura do ciclo.
- **Peso:** `GET /api/v3/openOrders` com `symbol` tem peso 6, conforme o comentário do R6.D3 em `ordens.rs`. Não consultei a documentação da Binance, porque a regra é não acessar a Binance. Somando com o `myTrades`, a leitura fica em 26 de peso por símbolo com posição, até 130 por minuto com 5 posições.

**Por que um método novo na interface:** o `ordens_abertas` do R6 recusa uma ordem de tipo que o robô não usa, como uma `LIMIT` aberta à mão, para que ela não suma da lista. Essa regra continua para o robô. O entrega R6.D3 deixou para a R7 decidir se estende o `TipoOrdem`. Não estendi, para que o robô nunca possa criar uma intenção `LIMIT`.

Em vez disso, `ordens_abertas_da_conta` devolve uma visão só para o alerta (`OrdemAbertaConta`):
- o client id e o tipo vêm como texto, como a corretora mandou;
- lado, quantidade, executado e preço são conferidos;
- um símbolo, um lado ou um número inválido tornam a resposta um erro.

A implementação padrão usa `ordens_abertas`, e é o que vale para o paper. A falsa e o cliente Binance têm a implementação própria. Um client id válido entra no cache dos negócios (R6), e isso poupa a consulta de peso 4 quando a ordem executar.

## `autotrade operador liberar` (aprovado como proposto)
```
autotrade operador --banco estado/binance-demo.db vendas-manuais
autotrade operador --banco estado/binance-demo.db liberar --simbolo BTC/USDT --qtd 0.5 \
    --autor dono --motivo "vendi 0,5 no app" [--venue binance] [--ambiente demo|producao] [--conta principal]
```

- **`vendas-manuais`:** mostra, por conta e símbolo com posição do robô:
  - a posição;
  - o vendido à mão e ainda não liberado;
  - os negócios que provam a venda.
- **`liberar`:** numa transação `IMMEDIATE`, o banco recusa o pedido e não grava nada se acontecer qualquer um destes casos:
  - falta autor ou motivo;
  - a quantidade é ≤ 0;
  - o mercado não é spot (futuros chegam na R8);
  - há ordem do robô sem desfecho no símbolo (`PREPARADA`, `EM_ENVIO`, `ABERTA`, `PARCIAL`, `INCERTA` ou `EM_CONCILIACAO`): uma saída em andamento poderia vender a parte liberada;
  - não há posição do robô no símbolo;
  - a quantidade é **maior que a posição do robô**;
  - a quantidade é maior que as **vendas manuais ainda livres**: fills de venda sem intenção do robô na mesma venue, ambiente, conta, mercado e símbolo, feitos **desde que a posição abriu**, menos o que já serviu de prova.
- **O que fica gravado:**
  - a liberação, com autor, motivo, quantidade e orçamento devolvido;
  - as provas em `liberacao_fills`: os fills usados e quanto de cada, das vendas mais antigas para as mais novas.
- **Efeito na posição:** `posicoes_abertas` desconta a quantidade liberada. Assim a venda do stop ou do sinal pede só o que ainda é do robô, e o teste do motor confere isso.
- **Efeito no orçamento:** o orçamento proporcional volta, com a mesma regra de uma saída do robô (SPEC-002 P7, `devolver_quantidade`). Por exemplo: 60 USDT por 2 BTC, liberando 0,5 BTC, devolvem 15 USDT.
- **Escolha da conta:** se o banco tiver uma só conta do robô no spot, ela é usada. Com mais de uma, o comando pede `--venue`, `--ambiente` e `--conta`.

**Aviso no ciclo:** enquanto houver venda manual livre num símbolo com posição do robô, o resumo mostra:

```
AVISO: BTC/USDT tem 0.5 vendido fora do robô e não liberado; a posição do robô ainda o conta. Confira e use `autotrade operador liberar`
```

**A liberação não acontece sozinha.** Só o operador libera. O robô avisa, e o banco confere a prova.

**Por que "desde que a posição abriu":** a primeira leitura dos negócios de um símbolo traz o histórico manual da conta (R7.D4). Uma venda manual antiga, de antes da posição do robô, não prova nada sobre ela.

**Uma liberação antiga não afeta uma posição nova.** A posição é a soma dos fills do robô menos as liberações. Quando o robô vende o resto, a soma chega a zero, e uma posição aberta depois começa do zero (há teste).

## Testes novos
| Teste | Prova |
|---|---|
| `liberar_venda_manual_tira_da_posicao_e_devolve_o_orcamento` (armazenamento) | a posição cai de 2 para 1,5; 15 de 60 voltam ao orçamento; a mesma venda não prova duas vezes; o robô vende o resto e o orçamento volta inteiro; uma posição nova não perde nada |
| `liberacao_usa_as_vendas_mais_antigas_primeiro` | provas m1 0,3 + m2 0,2; depois, só m2 0,2 |
| `liberacao_recusada_nao_grava_nada` | sem posição; venda antes da posição; compra manual; venda de outra conta, ambiente ou mercado; autor ou motivo vazios; qtd 0 ou negativa; futuros ("só spot"); mais que a posição; saída do robô sem desfecho; depois, liberar a posição inteira |
| `venda_do_robo_nao_prova_liberacao` | uma saída do robô preenchida não serve de prova e reduz a posição como sempre |
| `liberacao_e_suas_provas_sao_imutaveis` | `UPDATE` e `DELETE` nas duas tabelas e autor em branco são recusados pelo banco |
| `ordens_abertas_da_conta_trazem_as_do_robo_e_as_manuais` (falsa) | robô + manual; a manual não aparece no `ordens_abertas` estrito; limite e falha |
| `ordens_abertas_da_conta_trazem_a_manual_de_qualquer_tipo_com_preco` (Binance, servidor local) | `LIMIT` com preço, `MARKET` sem preço, client id fora do padrão aceito; símbolo, lado ou preço inválidos dão erro |
| `ordem_manual_aberta_vira_alerta_e_o_robo_nao_mexe_nela` (motor) | só a manual vira alerta; a `PARCIAL` do robô não; nada é criado nem cancelado; o alerta se repete até a ordem fechar; símbolo sem posição não é lido |
| `falha_nas_ordens_abertas_e_anotada_e_so_o_limite_interrompe` | o limite interrompe (ETH não é lido); outra falha segue; negócios falhando não impedem ler as ordens abertas |
| `venda_manual_e_avisada_ate_liberar_e_a_venda_do_stop_respeita_a_liberacao` | o aviso aparece a cada ciclo até liberar; depois, o stop vende `QTD − 0,5` |
| `negocio_de_outra_venue_conta_ambiente_ou_mercado_nao_e_gravado` (ampliado) | X1 e X2 |
| `operador_lista_e_libera_venda_manual` (CLI, binário) | lista; com duas contas pede a escolha; símbolo ou quantidade inválidos; acima do vendido; liberação com provas e orçamento; a lista some da conta liberada |
| `resumo_mostra_a_leitura_e_alerta_a_divergencia` (ampliado) | linhas do ALERTA de ordem aberta (quantidade em aberto, preço ou "mercado") e do AVISO de venda manual |

## Mutações
Cada mutação foi aplicada sozinha, com os testes do crate afetado, e o original foi restaurado e conferido com `cmp`. **As 34 foram pegas**, incluindo X1 e X2 do revisor. Na primeira rodada, L4 sobreviveu: nenhum teste tinha uma venda do próprio robô entre as provas candidatas. O teste `venda_do_robo_nao_prova_liberacao` foi acrescentado, e L4 foi pega na segunda rodada.

| Id | Mutação | Pega por |
|---|---|---|
| X1 | a leitura não confere o ambiente do fill (mutação do revisor) | negocio_de_outra_venue_conta_ambiente_ou_mercado_… |
| X2 | a leitura não confere o mercado do fill (mutação do revisor) | idem |
| L1 | a posição não desconta o liberado | liberar_venda_manual_…, liberacao_usa_…, liberacao_recusada_… |
| L2 | venda manual de antes da posição abrir vale como prova | liberacao_recusada_… |
| L3 | compra manual vale como prova | idem |
| L4 | venda do robô vale como prova | venda_do_robo_nao_prova_liberacao |
| L5 | o já usado como prova não é descontado | liberar_venda_manual_…, liberacao_usa_… |
| L6 | sem a checagem de autor e motivo (só o `CHECK` do banco segura, com outro erro) | liberacao_recusada_… |
| L7 | quantidade 0 aceita | idem |
| L8 | futuros aceito | idem ("só spot") |
| L9 | ordem do robô sem desfecho não impede | idem |
| L10 | mais que a posição aceito | idem |
| L11 | mais que as vendas livres aceito | liberar_venda_manual_…, liberacao_recusada_… |
| L12 | o orçamento devolvido vem das entradas do lado errado (nada volta) | idem |
| L13 | prova usa a venda inteira, não só o que falta | liberacao_usa_… |
| L14 | o que falta não diminui | idem |
| L15 | `devolver_quantidade` não soma o que voltou | liberar_venda_manual_…, liberacao_recusada_… |
| L16, L17 | sem as triggers contra `UPDATE` em `liberacoes` e `DELETE` em `liberacao_fills` | liberacao_e_suas_provas_sao_imutaveis |
| L18 | sem o `CHECK` de autor | idem |
| B1 | preço "0" (ordem a mercado) vira `Some(0)` | ordens_abertas_da_conta_trazem_a_manual_… |
| B2 | ordem aberta de outro símbolo aceita | idem |
| O1 | toda ordem aberta vira alerta, inclusive as do robô | ordem_manual_aberta_vira_alerta_… |
| O2 | o teste de "é do robô" invertido | idem, falha_nas_ordens_abertas_… |
| O3 | o limite de taxa não interrompe | falha_nas_ordens_abertas_…, limite_de_taxa_… |
| O4 | o aviso de venda manual sai mesmo com zero livre | venda_manual_e_avisada_… |
| O5 | o aviso de venda manual nunca sai | idem |
| O6 | as ordens abertas não são lidas | ordem_manual_aberta_…, falha_nas_ordens_abertas_… |
| C1 | `--conta` não filtra | operador_lista_e_libera_venda_manual |
| C2 | `--ambiente` não filtra | idem |
| C3 | o ALERTA mostra a quantidade total, não a em aberto | resumo_mostra_… |
| C4 | o AVISO pula o primeiro símbolo | idem |
| C5 | `vendas-manuais` lista símbolo sem nada livre | operador_lista_e_libera_venda_manual |

## Saída de fmt, clippy e cargo test
```
cargo fmt --all --check                                → exit 0
cargo clippy --workspace --all-targets -- -D warnings  → Finished, 0 avisos
cargo test --workspace --no-fail-fast                  → 425 passed, 0 falhas
```
Pytest da referência: `10 passed`. `cenarios.py`: 6 testes OK. Nenhuma pasta `autotrade-*` sobra em `%TEMP%`.

## Riscos
- **A liberação confia no operador.**
  - Ela exige uma venda manual gravada e nunca passa da posição do robô.
  - Mas, se o operador vendeu à mão e depois recomprou à mão, a posição continua na corretora, e a liberação a tiraria do robô.
  - Por isso o comando pede autor e motivo e mostra os negócios de prova. A compra manual não entra na conta: não há como saber de quem é a posição.
- **Liberar com o robô rodando.**
  - A liberação não trava o banco, igual ao `rejeitar`. A transação confere que não há ordem do robô sem desfecho no símbolo.
  - Se o ciclo já tiver lido a posição antes da liberação, uma venda daquele ciclo pode pedir a quantidade antiga. A Binance recusa por saldo, e o ciclo seguinte já vê a posição nova.
  - Nada é reenviado (regra 5).
- **Ordem manual aberta é só alerta.** O robô não cancela e não reduz a venda por causa dela. O operador decide se fecha a ordem ou se libera depois que ela executar.
- **Stream (user data stream): fora da R7b**, por decisão da revisão. O limite conhecido, de até um intervalo de ciclo de atraso, vai para `docs/runbooks/operacao.md` na R9. Os comandos do operador também vão para o runbook na R9: hoje ele não os descreve.
- **Nenhum teste contra a Binance real nem contra a demo.** Os testes usam a `ExchangeFalsa` e servidores locais em 127.0.0.1.

## Como desfazer
`git revert 2b9efc6`. A migração V8 só cria tabelas. Um banco que já passou pela V8 não abre num binário anterior, porque o binário recusa banco de versão mais nova. Para voltar com um banco já migrado, use a cópia anterior do banco.
