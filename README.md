# Lidera Auto Trade

Robô que opera automaticamente na **Binance** guiado por indicadores técnicos. Hoje roda a
estratégia **EMA Cross** no **spot** e em **futuros USDⓈ-M**, com três modos: **backtest**,
**paper** (simulação ao vivo) e **real** (conta demo por padrão).

> ⚠️ Trading envolve risco de perda total. Resultados passados não garantem resultados futuros.
> O projeto está em **desenvolvimento e homologação**: não há aptidão declarada para dinheiro real.
> Antes de qualquer uso real, conclua o **Marco A** do roteiro (recuperação de ordens).

## Situação atual (29/12/2026)

| Área | Estado |
|---|---|
| Estratégia EMA Cross (9/21, filtro EMA 200 opcional) | ✅ implementada e testada |
| Backtest candle a candle com taxas e slippage | ✅ |
| Paper trading com preços reais | ✅ |
| Modo real (demo/testnet e dinheiro real com dupla confirmação) | ⚠️ funciona, mas sem recuperação de ordem incerta |
| Recuperação de ordens, reserva e conciliação (Marco A) | ⏳ pendente — ver [SPEC-003](specs/SPEC-003-ciclo-de-ordens.md) |
| Dados normalizados e replay (Marco B) | ⏳ |
| Comparação baseline × indicadores × IA (Marco C) | ⏳ |
| Homologação: testnet, modo sombra (Marco D) | ⏳ |

Detalhes e pendências em [docs/lidera-auto-trade/RETOMADA.md](docs/lidera-auto-trade/RETOMADA.md).

## Início rápido (Windows / PowerShell)

```powershell
cd D:\Sites\AUTOTRADE
py -3 -m venv .venv
.venv\Scripts\activate
pip install -r requirements.txt
python -m pytest                       # 10 testes, sem rede
python main.py backtest                # top 15 pares por volume, 180 dias, 1h
python main.py paper                   # simula ao vivo, não envia ordens
```

Modo real (conta demo da Binance, dinheiro fictício):

```powershell
copy .env.example .env                 # preencha as chaves da demo.binance.com
python main.py real
```

Dinheiro real exige `testnet: false` no `config.yaml`, a flag `--confirmo-dinheiro-real` e digitar
`OPERAR`. Crie a chave **sem permissão de saque** e restrita ao seu IP. Nunca cole chaves em chats.

Mais exemplos de linha de comando em [docs/operacao.md](docs/operacao.md).

## Como funciona, em uma figura

```mermaid
flowchart LR
    B[(Binance<br/>ccxt)] -->|candles e preços| D[dados.py]
    D -->|só candles fechados| E[estrategia.py<br/>EMA Cross]
    E -->|sinal +1 / -1| R[robo.py<br/>laço]
    R -->|tamanho, stop, alvo| K[risco.py]
    R -->|abrir / fechar| C{corretoras.py}
    C -->|paper| P[CorretoraPaper<br/>simulada]
    C -->|real/demo| X[CorretoraReal] -->|ordens| B
    P & X --> S[(estado/*.json)]
    P & X --> L[(logs/operacoes_*.csv)]
```

Arquitetura completa em [docs/arquitetura.md](docs/arquitetura.md) e fluxogramas em
[docs/fluxogramas.md](docs/fluxogramas.md).

## Estrutura do repositório

```
main.py                 linha de comando: backtest | paper | real
config.yaml             parâmetros (mercado, pares, timeframe, estratégia, risco, custos)
.env.example            modelo das chaves (o .env real nunca vai para o Git)
robo/
  config.py             leitura e validação do config, credenciais, taxa e alavancagem
  dados.py              conexão ccxt, seleção de pares, candles, cache, CSV
  indicadores.py        EMA
  estrategia.py         sinais EMA Cross (interface calcular_sinais)
  risco.py              tamanho da posição, stop e alvo
  backtest.py           simulador histórico e métricas
  corretoras.py         CorretoraPaper e CorretoraReal, estado persistido
  robo.py               laço ao vivo (paper/real)
tests/                  testes automáticos (pytest, sem rede)
docs/                   documentação, diagramas, ADRs e roteiro
specs/                  especificações funcionais (como está e o que vem)
ferramentas/            instalador dos agentes, skills e settings do Claude Code
.claude/agents/         agentes do Claude Code para este projeto
.claude/skills/         skills do Claude Code (pacote lidera-trade-* + skills do robô)
CLAUDE.md               regras para o Claude Code trabalhar neste repositório
```

## Documentação

| Documento | Conteúdo |
|---|---|
| [docs/README.md](docs/README.md) | Índice geral |
| [docs/arquitetura.md](docs/arquitetura.md) | Componentes, sequência de um ciclo, estados, arquitetura-alvo |
| [docs/fluxogramas.md](docs/fluxogramas.md) | Ciclo ao vivo, decisão de entrada, backtest, travas do modo real |
| [docs/estrategia-ema-cross.md](docs/estrategia-ema-cross.md) | Regras da estratégia e parâmetros |
| [docs/risco.md](docs/risco.md) | Regras de risco e exemplo numérico |
| [docs/operacao.md](docs/operacao.md) | Como rodar, arquivos gerados, segurança das chaves, incidentes |
| [docs/roadmap.md](docs/roadmap.md) | Marcos A–D |
| [docs/adr/](docs/adr/) | Decisões de arquitetura |
| [specs/](specs/) | SPEC-001 a SPEC-004 |
| [docs/lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md](docs/lidera-auto-trade/GUIA-LIDERA-AUTO-TRADE.md) | Guia de engenharia (pacote Lidera) |

## Claude Code

Os agentes e as duas skills do robô ficam em `ferramentas/claude/`. Instale uma vez em `.claude/`
(não sobrescreve nada que já exista):

```powershell
py -3 ferramentas\instalar_claude.py            # simula
py -3 ferramentas\instalar_claude.py --aplicar  # grava
```

Depois abra o Claude Code nesta pasta. Ele lê o [CLAUDE.md](CLAUDE.md) e encontra:

- **Skills** (`/nome`): `/lidera-trade-mapear`, `/lidera-trade-ordens`, `/lidera-trade-risco`,
  `/lidera-trade-backtest`, `/lidera-trade-indicadores` e as demais do pacote, além de
  `/robo-nova-estrategia` e `/robo-rodar-backtest`, próprias deste código.
- **Agentes**: `revisor-risco`, `engenheiro-binance`, `analista-backtest`, `auditor-seguranca`.

Primeira missão sugerida: `/lidera-trade-mapear` seguida de `/lidera-trade-ordens` para o Marco A
(texto completo no guia, seção 1).
