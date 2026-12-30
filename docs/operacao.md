# Operação

## Instalação (Windows)

```powershell
cd D:\Sites\AUTOTRADE
py -3 -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
python -m pytest
```

Requer Python 3.10 ou mais novo.

## Comandos

```powershell
# Backtest
python main.py backtest                                   # config.yaml (auto = top 15 por volume)
python main.py --pares BTC/USDT,ETH/USDT --timeframe 4h backtest --dias 365
python main.py --mercado futuros backtest
python main.py backtest --csv meus_candles.csv            # offline: ts,open,high,low,close,volume

# Paper (preços reais, ordens simuladas)
python main.py paper

# Real — conta demo (testnet: true no config.yaml)
python main.py real

# Real — dinheiro real (testnet: false) — exige digitar OPERAR
python main.py real --confirmo-dinheiro-real
```

Opções globais vêm **antes** do comando: `--config`, `--mercado`, `--pares`, `--timeframe`.

## Arquivos gerados (fora do Git)

| Caminho | Conteúdo |
|---|---|
| `logs/robo.log` | Log do laço ao vivo |
| `logs/operacoes_paper.csv`, `operacoes_demo.csv`, `operacoes_real.csv` | Cada abertura e fechamento |
| `logs/backtest_resultado.csv` | Tabela do último backtest |
| `estado/<modo>_<mercado>.json` | Posições abertas pelo robô, último candle por par, capital do início do dia (e caixa no paper) |
| `dados/*.csv` | Cache de candles (válido por 1 hora) |

Para recomeçar o paper do zero, pare o robô e apague `estado/paper_<mercado>.json`.

## Chaves da Binance

1. Copie `.env.example` para `.env` e preencha `BINANCE_API_KEY` e `BINANCE_API_SECRET`.
2. Para a demo, gere as chaves em demo.binance.com → API Management.
3. Para conta real: **sem permissão de saque**, restrita ao seu IP, uma chave por robô/ambiente.
   Isto vale para a chave de trade. Saques (SPEC-006, uso futuro) usam outra chave, sem trade.
4. Nunca envie chaves por chat, e-mail ou commit. O `.gitignore` já exclui o `.env`.
5. Se suspeitar de vazamento: revogue a chave na Binance, gere outra e confira ordens e acessos.

## O robô só administra o que abriu

Posições abertas à mão, ou por outro robô, não são vistas. **Atenção**: em futuros,
`CorretoraReal.fechar` chama `cancel_all_orders(par)`, o que cancela também ordens manuais
abertas naquele par.

## Incidentes (resumo do guia, seção 7)

| Situação | O que fazer hoje | Evidência para retomar |
|---|---|---|
| Robô caiu com posição aberta | Reinicie: o estado em JSON é relido | Conferir na Binance se a posição bate com `estado/` |
| Timeout ao enviar ordem | Pare o robô e confira na Binance se a ordem existe | Posição registrada à mão ou removida |
| Feed atrasado / Binance fora | O laço registra e tenta no próximo ciclo | Preços atualizados no log |
| Chave exposta | Revogue na Binance, troque no `.env` | Auditoria de ordens e acessos |
| Perda diária atingida | Nada: o robô só fecha até virar o dia UTC | — |

Parar o robô (Ctrl+C) **não** cancela ordens nem fecha posições.

## Limite do ambiente na nuvem

O Claude na nuvem não alcança a API da Binance. Backtest com dados reais, paper e demo rodam
no seu computador.
