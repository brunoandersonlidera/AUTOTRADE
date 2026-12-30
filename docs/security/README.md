# Segurança

Regras que valem para todo o projeto (detalhe em `CLAUDE.md`):

- Chaves só no `.env`; nunca ler, imprimir, copiar ou pedir. Credenciais de outros serviços
  ficam em `.secret/`, fora do git.
- A chave de trade da Binance não tem permissão de saque. Saque usa chave separada
  (SPEC-006, regras T1–T7, propostas).
- O padrão é a conta demo (`testnet = true`). Dinheiro real exige `testnet = false`,
  `--confirmo-dinheiro-real` e digitar `OPERAR`.
- Nenhuma nova tentativa automática de criar ou cancelar ordem.
- Revisão de segurança: agent `auditor-seguranca` em `ferramentas/claude/agents/`.
- Como agir num incidente: [../runbooks/operacao.md](../runbooks/operacao.md).
