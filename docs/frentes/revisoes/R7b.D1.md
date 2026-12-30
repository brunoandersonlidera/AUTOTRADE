# Revisão R7b.D1 — Leitura contínua dos negócios e alerta de negócio repetido

**Veredito: APROVADO**, com duas obrigações para o D2.

Revisado em main e29f431, no clone Linux do revisor, sem rede.

```
cargo fmt --all --check                                → ok
cargo clippy --workspace --all-targets -- -D warnings  → 0 avisos
cargo test --workspace --no-fail-fast                  → 414 passed, 0 falhas
```

## O que conferi
- A leitura não cria, não cancela e não muda o estado de nenhuma intenção. Ela só grava fills, e a gravação é idempotente pela chave do negócio.
- Fills de ordens manuais são gravados, mas não mudam a posição, conforme a R7.D4. Também não devolvem orçamento: `devolver_por_saida` só aceita fills de intenções de saída do robô.
- A venda `INCERTA` cujo negócio aparece na leitura zera a posição sem nova venda. Isso é mais seguro que antes, e a intenção continua `INCERTA` até a reconciliação. A mudança do teste antigo está aceita.
- O alerta de repetido vale para todos os caminhos que gravam fill. O gravado vale, e a tabela de divergências é imutável.
- O limite de taxa interrompe a leitura, e outra falha só pula o símbolo.
- O peso fica em até cerca de 100 por minuto com 5 posições, bem abaixo de 6000.

## Mutações do revisor
| Id | Mutação | Resultado |
|---|---|---|
| X1 | a leitura não confere o **ambiente** do fill | **sobrevive** |
| X2 | a leitura não confere o **mercado** do fill | **sobrevive** |
| X3 | venda manual (sem intenção) devolve orçamento | pega (`so_saida_do_robo_no_lado_oposto_e_na_mesma_conta_devolve`) |

X1 e X2 não bloqueiam. O cliente de cada ambiente e mercado só devolve os próprios negócios, e um fill de outro ambiente ou mercado ficaria em outra chave, sem tocar a posição. Mesmo assim, o código diz que filtra, então isso precisa de teste.

## Obrigações para o D2
1. **Testes de X1 e X2:** ampliar `negocio_de_outra_venue_ou_conta_nao_e_gravado` com um negócio de outro ambiente e outro de outro mercado.
2. **Ordens manuais abertas: sim, ler e avisar.** Responde à pergunta do dev.
   - **Por quê:** a Binance bloqueia o saldo de uma ordem aberta. Uma venda manual pendente numa posição do robô faz a **venda de stop do robô ser recusada por saldo**, e a posição fica sem proteção sem que ninguém saiba.
   - **O que fazer:** o D2 lê `openOrders` dos símbolos com posição do robô, a cada ciclo, junto com a leitura de negócios. Toda ordem aberta cujo client id não é de uma intenção do robô gera um ALERTA com símbolo, lado, quantidade e preço.
   - **Limites:** só alerta. O robô não cancela nem muda nada. O peso extra é de 6 por símbolo; confira o peso vigente na documentação da Binance.

## Decisões sobre o plano da R7b
- **D2 (`autotrade operador liberar`): aprovado como proposto.**
  - O operador libera até a quantidade das vendas manuais gravadas e ainda não liberadas, numa tabela imutável com autor, motivo e os fills de prova.
  - A quantidade liberada sai da posição do robô e devolve o orçamento proporcional.
  - Nunca é possível liberar mais que a posição do robô no símbolo.
  - Inclui as duas obrigações acima.
- **Stream (user data stream): fica fora da R7b.** O polling por ciclo cobre as ordens e os negócios do robô e os negócios manuais dos símbolos com posição. O atraso é de até um intervalo de ciclo, 60 s por padrão. Isso fica registrado como limite conhecido em `docs/runbooks/operacao.md`, na R9.
- Com o D2 aprovado, a R7b fecha.
