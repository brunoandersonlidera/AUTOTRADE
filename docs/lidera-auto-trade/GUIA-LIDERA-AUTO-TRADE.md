# Lidera Auto Trade | Guia de engenharia para Claude Code
Edição 1.0 · 29/12/2026 · Uso em desenvolvimento e homologação

## 1. Comece aqui
O produto descrito automatiza operações por API a partir de indicadores, sinais e IA. O repositório e as demais exchanges ainda precisam ser identificados. Binance Spot é o primeiro contrato proposto. Coinbase Advanced e Kraken Spot são casos comparativos. Nenhuma configuração financeira, estratégia ou conta real foi escolhida.

Extraia o ZIP fora do projeto. Abra o PowerShell na pasta extraída. Com Python 3.9+ execute as três linhas, ajustando o destino para uma pasta de projeto existente. No Linux use python3 e o caminho correspondente.

```powershell
py -3 cenarios.py
py -3 instalar.py "C:\Projetos\LideraAutoTrade"
py -3 instalar.py "C:\Projetos\LideraAutoTrade" --aplicar
```

O instalador simula por padrão. Copia as skills para .claude/skills e o material de apoio para docs/lidera-auto-trade. Não altera CLAUDE.md nem as skills anteriores. Em conflito compare os arquivos antes de mesclar. Para desinstalar, reverta apenas os arquivos adicionados após conferir o diff. A instalação manual consiste em copiar .claude/skills/lidera-trade-* e os documentos com cenarios.py para os destinos indicados.

### Primeira missão para colar no Claude Code
> /lidera-trade-mapear Leia docs/lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md e as instruções locais. Faça o inventário do robô sem executar inicializadores com conectividade real. Implemente o marco A em caminho isolado usando o stack encontrado. Use as skills de ordens, risco e conciliação. Reproduza a falha de timeout após aceite e demonstre por teste a ausência de segundo envio mesmo após reinício. Execute as verificações locais e registre evidências e pendências em docs/lidera-auto-trade/RETOMADA.md. Preserve funcionalidades e dados existentes. Não acesse contas, chaves ou ambientes reais.

## 2. Entregas em ordem de dependência
**A · Recuperação de ordens.** Mapeie os pontos que podem criar ordens. Implemente um adaptador falso, persistência local de teste, reserva transacional, identificação de decisão e reconciliação após queda. Faça o teste falhar no caminho defeituoso antes de corrigir. Se o projeto estiver vazio, crie um primeiro fluxo executável com banco temporário. O script cenarios.py exemplifica invariantes em memória. A prova de reinício deve usar o banco do projeto.

**B · Mercado e sinais.** Normalize eventos brutos e produza candles fechados com procedência. Implemente um indicador de referência, uma fonte externa simulada e uma política de conflito. Exija equivalência entre replay e atualização incremental. Nenhuma rede é necessária neste marco.

**C · Modelos e simulação.** Compare baseline, indicadores, sinais e IA nas mesmas janelas. Entregue relatório fora da amostra, custos, casos de abstenção e riscos do modelo. Avalie um segundo adaptador somente após confirmar plataforma e produto.

**D · Homologação.** Compare replay, paper trading local, testnet e modo sombra. No modo sombra compute intenções sem transmitir ordens. Executar em ambiente conectado requer escopo autorizado e credenciais próprias desse ambiente. A ativação real fica fora deste pacote. Registre responsáveis, limites aprovados, incidentes simulados, evidências e plano de retorno.

## 3. Arquitetura e contratos
Preserve a stack do robô se ela atender aos testes. Uma opção para projeto novo é Rust para processamento e execução, PostgreSQL para estado durável, Python para pesquisa e um painel TypeScript. Comece com módulos e interfaces no mesmo repositório. Separe processos quando existir necessidade de isolamento ou desempenho medida. Reutilize autenticação, auditoria e observabilidade da Lidera mediante contratos. Mantenha o significado de fill, risco e instrumento no domínio de negociação.

Fluxo principal — adaptador de mercado → eventos normalizados → indicadores e sinais → política de decisão → risco e reserva → emissor → exchange. Eventos privados e consultas alimentam o reconciliador, que atualiza o livro contábil e as reservas. O painel consulta projeções e registra comandos auditados. Apenas o emissor autorizado possui capacidade de envio.

| Contrato | Campos mínimos propostos |
|---|---|
| MarketEvent | venue, product, instrument, source_id, event_at, received_at, available_at, sequence, payload_version |
| Signal | id, source, strategy_version, instrument, as_of, expires_at, direction, evidence, feature_snapshot |
| ModelOutput | model_version, horizon, as_of, valid_until, abstain, score, reason_codes |
| Intent | decision_id, tenant, account, environment, venue, product, instrument, side, order_type, qty_unit, qty, limit_price, policy_version |
| RiskDecision | intent_id, verdict, reason_codes, reservation_id, inputs_hash, evaluated_at |
| Fill | venue, account, product, symbol, order_id, trade_id, qty, price, commission, commission_asset, time |
| JournalEntry | source_id, asset, signed_amount, account, recorded_at, reversal_of |

Guarde decimais exatos como NUMERIC ou inteiros escalados. No JSON use strings decimais e unidades explícitas. Preserve tempos UTC, precisão da fonte e instante de disponibilidade. A chave de deduplicação inclui ambiente, organização, conta, corretora e produto. Não trate IDs como globais. Use um ID por decisão e perna legítima. Uma nova tentativa de transporte não cria nova decisão.

## 4. O caso crítico de execução
1. A transação verifica a versão da política e bloqueia o orçamento compartilhado. Registra intenção única, reserva e trabalho pendente juntos.
2. O emissor valida liderança, pausa, idade, saldo e filtros. Persiste o início da tentativa antes da chamada. Um trabalho retomado nesse estado entra em reconciliação. Um registro de fila por si só não garante execução única na exchange.
3. Na Binance, -1007 pode deixar o resultado desconhecido [1]. Preserve reserva, procure executionReport [3], consulte a ordem por identificador e confronte negócios. Uma consulta negativa isolada não comprova ausência. Limite tentativas de consulta e encaminhe casos inconclusivos ao operador. Não reenvie por impulso nem mude de exchange.
4. Modele estados locais PREPARADA, EM_ENVIO, INCERTA, ABERTA, PARCIAL, PREENCHIDA, CANCELADA, EXPIRADA e REJEITADA. Cancelamento solicitado é uma intenção separada. Uma resposta antiga não reabre uma ordem terminal. Processe fills tardios sem duplicar. Se o acumulado divergir, mantenha a conta em conciliação.
5. Em cancelamento parcial confirmado, libere apenas a reserva restante após conferir fills. Exemplo fictício sem comissão na cotação, compra de 2 unidades a 10, execução de 0,5 e cancelamento do restante. A reserva inicial é 20, o débito é 5 e a liberação é 15. Uma taxa em terceiro ativo gera lançamento próprio.
6. Separe taxa, quantidade e valor financeiro. Não confunda saldo disponível com patrimônio. Retire aportes e retiradas do resultado de negociação. Marque avaliação como incompleta quando faltar cotação de uma taxa.

## 5. Pesquisa aplicada às integrações
| Evidência oficial | Decisão de engenharia proposta |
|---|---|
| Binance define filtros de preço, lote e valor por símbolo [2] | Atualizar metadados e revalidar após quantização sem elevar exposição automaticamente. |
| Binance publica estado da ordem e dados das execuções [3] | Correlacionar REST e stream, tolerar eventos fora de ordem e auditar taxas. |
| A atualização kline indica fechamento [4] | Distinguir barra provisória de barra final e testar reconexão. |
| Binance Spot Testnet pode apagar ordens e saldos em resets [9] | Guardar evidências locais e marcar a geração do ambiente de teste. |
| Coinbase Advanced oferece respostas simuladas no sandbox [5] | Testar formato e erros, sem inferir liquidez ou desempenho. |
| Kraken fornece cancelamento coletivo temporizado [6] | Verificar o alcance na conta e o efeito em ordens protetivas ou manuais antes de considerar o recurso. Manter desligado no kit. |

Para Binance Spot, conferir na documentação vigente os contratos de GET /api/v3/exchangeInfo, GET /api/v3/order, GET /api/v3/openOrders, GET /api/v3/myTrades e POST /api/v3/order antes de implementar. Centralizar limites por IP e conta, observar cabeçalhos e respeitar Retry-After. Em 429 suspender chamadas afetadas e em 418 respeitar bloqueio. Reservar capacidade para consultas críticas. Não aplicar retentativa de leitura a criação ou cancelamento. Documentar renovação de conexão e recuperação de lacunas.

Para derivativos, criar outro perfil somente se solicitado. Exigir margem, modo de posição, preço de marcação, funding, liquidação e regras de redução de posição. Não herdar silenciosamente parâmetros do Spot.

## 6. Indicadores, sinais e IA
Registre definição de cada variável e instante mais cedo em que seria conhecida. Exemplo de conjunto de pesquisa, sem regra de compra ou venda — tendência por médias, oscilação por RSI, amplitude por ATR, liquidez por spread e volume. Sinais derivados do mesmo preço não são votos independentes. Trate notícias e webhooks como entradas não confiáveis. Valide origem, replay, horário, permissão e esquema.

Um modelo de previsão estima o alvo definido. Um modelo de linguagem pode classificar texto ou resumir evidências. Mantenha ambos sem credenciais e sem permissão para escolher conta ou mudar limites. Exemplo de resposta sintética válida para abstenção:

```json
{"model_version":"demo-1","as_of":"2026-01-01T12:00:00Z","valid_until":"2026-01-01T12:01:00Z","horizon":"5m","abstain":true,"score":null,"reason_codes":["STALE_INPUT"]}
```

Exija tipos, enumerações, campos obrigatórios, validade temporal e rejeição de campos adicionais. Um score só representa probabilidade se tiver interpretação definida e calibração avaliada. Se houver falha, pause a estratégia dependente. Preserve monitoramento de ordens em andamento. Registre respostas sanitizadas para replay sem consultar novamente o provedor.

### Protocolo de pesquisa reproduzível
- Divida por tempo [7]. Para rótulos de cinco minutos, exclua do treino toda amostra cujo desfecho alcance a validação. Em dados irregulares use horários reais. Ajuste normalização apenas dentro do treino. Reserve teste final intocado.
- Compare nas mesmas datas e orçamento fictício uma referência sem operações, estratégia sem IA e estratégia com IA. Informe todas as variantes tentadas. Não selecione hiperparâmetros no conjunto final.
- Registre fees, spread, slippage, latência, lotes, profundidade, rejeições e fills parciais. Não conte spread duas vezes quando já usou bid e ask. Um sinal calculado no fechamento só pode usar execução posterior à disponibilidade.
- Relate por janela número de decisões, operações, abstenções, giro, custo, resultado líquido, exposição, pior queda desde o pico e tempo de recuperação. Para probabilidades use também calibração e Brier score. Reporte cenários com custo e atraso maiores. Documente dados ausentes e sensibilidade ao período.
- Compare em sombra a previsão e o resultado após vencer o horizonte. Monitore mudança das entradas e degradação. Não promova novo modelo automaticamente. Resultados históricos não garantem desempenho futuro.

## 7. Operação e contingência
Exija limites aprovados de exposição, perda, quantidade de ordens, idade dos dados e desvio de preço. Sem configuração válida, impeça aumento de exposição. Consolide reservas entre estratégias e contas conforme o orçamento configurado. Registre fuso e definição de perda realizada e não realizada. Use chaves segregadas, sem saques, cofre de segredos e trilha com acesso restrito. Mantenha dados reais fora de prompts, logs e fixtures.

| Incidente | Contenção | Evidência para retomar |
|---|---|---|
| Feed atrasado | Suspender novas decisões afetadas | Snapshot válido, sequência íntegra e relógio conferido |
| Timeout ou queda do worker | Manter reserva e consultar histórico | Estado confirmado e ledger conciliado |
| Banco indisponível | Bloquear novos envios | Persistência recuperada e liderança única verificada |
| Chave exposta | Isolar emissor e acionar responsável pela revogação | Rotação confirmada e auditoria de ordens e acessos |
| Modelo degradado | Pausar dependentes e conservar gestão de ordens | Versão validada e avaliação documentada |

A pausa não cancela ordens abertas nem zera posições. O painel deve distinguir essas três ações e mostrar alcance, responsável, hora e confirmação. Toda retomada passa por conferência de saldo, posições, ordens e reservas. Uma reversão de software não desfaz negócios executados.

## 8. Catálogo de skills
- `/lidera-trade-mapear` — Mapear o Lidera Auto Trade e planejar migração sem interromper o robô.
- `/lidera-trade-binance` — Implementar e testar o adaptador Binance Spot.
- `/lidera-trade-exchanges` — Adicionar adaptadores para outras exchanges por contrato de capacidades.
- `/lidera-trade-mercado` — Normalizar candles, negócios e livro de ofertas para replay.
- `/lidera-trade-indicadores` — Implementar indicadores técnicos determinísticos e comparáveis.
- `/lidera-trade-sinais` — Combinar sinais internos, alertas e webhooks com validade.
- `/lidera-trade-ia` — Avaliar modelos preditivos e IA generativa para sinais de mercado.
- `/lidera-trade-backtest` — Executar backtest temporal e simulação realista de execução.
- `/lidera-trade-risco` — Construir limites determinísticos, reservas e pausa de emergência.
- `/lidera-trade-ordens` — Implementar ciclo de ordens, deduplicação e recuperação de estado incerto.
- `/lidera-trade-conciliacao` — Conciliar saldos, fills, taxas e posição com a exchange.
- `/lidera-trade-operacao` — Preparar observabilidade, segurança de chaves e recuperação operacional.

## 9. Evidência de entrega
Para cada skill rode um pedido explícito e outro em linguagem natural em sessões limpas. Use como controle negativo uma edição ortográfica sem relação com negociação. Registre qual skill foi selecionada e o resultado do teste abaixo. O Claude Code usa SKILL.md como unidade de instrução [8]. Os procedimentos financeiros precisam existir também em código testado.
 
- **lidera-trade-mapear** — Prove por teste que o cenário local não abre conexão externa e informe quais caminhos ainda não foram cobertos.
- **lidera-trade-binance** — Simule resposta perdida após aceite, rejeição por filtro e stream antes do REST. Exija uma única execução contabilizada.
- **lidera-trade-exchanges** — Mostre que dois IDs iguais em corretoras distintas não colidem e que um recurso indisponível gera diagnóstico.
- **lidera-trade-mercado** — Reproduza uma reconexão com duplicata, candle aberto e intervalo ausente. Comprove que a decisão só volta após consistência.
- **lidera-trade-indicadores** — Para preços 1,2,3,4 a média móvel simples de 3 produz ausente, ausente, 2, 3. Alterar o quarto preço não muda a terceira saída.
- **lidera-trade-sinais** — Envie o mesmo webhook duas vezes e dois sinais opostos simultâneos. Verifique deduplicação e política de conflito registrada.
- **lidera-trade-ia** — Teste resposta inválida, instrução hostil em notícia e mudança de distribuição. Compare fora da amostra com e sem IA incluindo custos e cobertura.
- **lidera-trade-backtest** — Produza relatório por janela com retorno líquido, drawdown, giro, exposição, custos, amostra e diferença para baseline. Alterar o futuro não altera decisões passadas.
- **lidera-trade-risco** — Duas solicitações de 60 com orçamento fictício de 100 não podem reservar 120. Verifique concorrência real no banco e falha entre reserva e envio.
- **lidera-trade-ordens** — Simule queda após envio antes do ACK, reinício e evento repetido. Verifique um envio, uma reserva e uma contabilização por negócio.
- **lidera-trade-conciliacao** — Compra parcial seguida de cancelamento conserva o executado. Uma taxa em terceiro ativo reduz só esse saldo e não é descontada duas vezes.
- **lidera-trade-operacao** — Apresente registro de incidente sintético, tempo até detecção, recuperação, divergências e evidência de que o worker antigo não envia ordens.

Ao encerrar registre revisão do Git, módulos alterados, comandos, resultados, arquivos, limitações, divergências, testes pendentes e próxima ação. No início seguinte confira o diff real. Não declare aptidão para produção com base em testes sintéticos.

## 10. Fontes primárias
1. [Binance · REST, timeout e códigos HTTP](https://developers.binance.com/docs/binance-spot-api-docs/rest-api/general-api-information)
2. [Binance · filtros](https://developers.binance.com/docs/binance-spot-api-docs/filters)
3. [Binance · eventos privados](https://developers.binance.com/docs/binance-spot-api-docs/user-data-stream)
4. [Binance · streams de mercado](https://developers.binance.com/docs/binance-spot-api-docs/web-socket-streams)
5. [Coinbase · sandbox](https://docs.cdp.coinbase.com/coinbase-app/advanced-trade-apis/sandbox)
6. [Kraken · cancelamento temporizado](https://docs.kraken.com/api/docs/websocket-v2/cancel_after)
7. [scikit-learn · validação temporal](https://scikit-learn.org/stable/modules/generated/sklearn.model_selection.TimeSeriesSplit.html)
8. [Anthropic · skills do Claude Code](https://code.claude.com/docs/en/skills)
9. [Binance · Spot Testnet](https://developers.binance.com/docs/binance-spot-api-docs/testnet/general-info)
