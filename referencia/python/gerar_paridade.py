"""Gera os arquivos de paridade usados pelos testes do Rust (SPEC-005, R0.D3).

Uso (na raiz do projeto):
    .venv\\Scripts\\python.exe referencia/python/gerar_paridade.py
    .venv\\Scripts\\python.exe referencia/python/gerar_paridade.py --saida outra/pasta

Reprodutível byte a byte em qualquer plataforma:
- candles feitos só com random.Random (semente fixa) e + - * /, sem exp/sin/gauss (que dependem
  da libm), com preços arredondados a 2 casas;
- os sinais e o backtest leem o candles.csv gravado (mesmo texto que o Rust vai ler);
- floats gravados com repr() (o menor texto que volta ao mesmo double); quebra de linha LF.

Não altera o comportamento do robô: só chama calcular_sinais e rodar_backtest da referência.
"""
import argparse
import copy
import csv
import json
import math
import random
import sys
from datetime import datetime, timedelta, timezone
from pathlib import Path

AQUI = Path(__file__).resolve().parent
sys.path.insert(0, str(AQUI))

from robo.backtest import rodar_backtest  # noqa: E402
from robo.config import carregar_config  # noqa: E402
from robo.dados import carregar_csv  # noqa: E402
from robo.estrategia import calcular_sinais  # noqa: E402

SEMENTE = 20261229
INICIO = datetime(2026, 1, 1, tzinfo=timezone.utc)
PASSO = timedelta(hours=1)
PRECO_INICIAL = 100.0
PAVIO = 0.003  # pavio máximo acima/abaixo do corpo
GAP = 0.02     # gap máximo da abertura em relação ao fechamento anterior (±2 %)
# (nome, candles, deriva por candle, variação máxima do fechamento, probabilidade de gap)
# O regime "volatil" existe para o backtest exercitar saída por stop e stop com gap na abertura.
REGIMES = [
    ("alta", 300, 0.0015, 0.006, 0.0),
    ("baixa", 300, -0.0015, 0.006, 0.0),
    ("lateral", 300, 0.0, 0.006, 0.0),
    ("volatil", 300, 0.0, 0.025, 0.15),
]


def gerar_candles() -> list[dict]:
    rng = random.Random(SEMENTE)
    linhas, fechamento, i = [], PRECO_INICIAL, 0
    for _nome, n, deriva, vol, prob_gap in REGIMES:
        for _ in range(n):
            abertura = round(fechamento, 2)
            u_gap, u_tam = rng.random(), rng.random()  # sorteados sempre, para a sequência não depender do regime
            if u_gap < prob_gap:
                abertura = round(abertura * (1 + GAP * (2 * u_tam - 1)), 2)
            fechamento = round(abertura * (1 + deriva + vol * (2 * rng.random() - 1)), 2)
            maxima = round(max(abertura, fechamento) * (1 + PAVIO * rng.random()), 2)
            minima = round(min(abertura, fechamento) * (1 - PAVIO * rng.random()), 2)
            volume = round(100 + 900 * rng.random(), 2)
            ts = (INICIO + i * PASSO).strftime("%Y-%m-%dT%H:%M:%SZ")
            linhas.append({"ts": ts, "open": abertura, "high": maxima, "low": minima, "close": fechamento, "volume": volume})
            i += 1
    return linhas


def _num(x) -> str:
    """Float como texto exato (repr); ausente (NaN/None) como campo vazio."""
    if x is None or (isinstance(x, float) and math.isnan(x)):
        return ""
    return repr(float(x))


def _ts(t) -> str:
    return t.strftime("%Y-%m-%dT%H:%M:%SZ")


def gravar_csv(caminho: Path, cabecalho: list[str], linhas: list[list[str]]):
    with open(caminho, "w", newline="", encoding="utf-8") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(cabecalho)
        w.writerows(linhas)


def gravar_json(caminho: Path, dados: dict):
    with open(caminho, "w", newline="\n", encoding="utf-8") as f:
        f.write(json.dumps(dados, indent=2, ensure_ascii=False, allow_nan=False) + "\n")


def gravar_sinais(df, cfg_estrategia: dict, caminho: Path):
    s = calcular_sinais(df, cfg_estrategia)
    cab = ["ts", "ema_rapida", "ema_lenta", "sinal", "permite_long", "permite_short"]
    com_tendencia = bool(cfg_estrategia.get("filtro_tendencia"))
    if com_tendencia:
        cab.append("ema_tendencia")
    linhas = []
    for ts, r in s.iterrows():
        linha = [_ts(ts), _num(r["ema_rapida"]), _num(r["ema_lenta"]), str(int(r["sinal"])),
                 "true" if r["permite_long"] else "false", "true" if r["permite_short"] else "false"]
        if com_tendencia:
            linha.append(_num(r["ema_tendencia"]))
        linhas.append(linha)
    gravar_csv(caminho, cab, linhas)


def gravar_backtest(df, cfg: dict, caminho: Path):
    res = rodar_backtest(df, cfg, "SINTETICO/USDT")
    ops, curva = res.operacoes, res.curva
    ganhos = [o.resultado for o in ops if o.resultado > 0]
    perdas = [-o.resultado for o in ops if o.resultado <= 0]
    dd = float(((curva / curva.cummax()) - 1).min() * 100) if curva is not None and len(curva) else 0.0
    dados = {
        "gerado_por": "referencia/python/gerar_paridade.py",
        "candles": "candles.csv",
        "parametros": {
            "mercado": cfg["mercado"],
            "estrategia": cfg["estrategia"],
            "risco": cfg["risco"],
            "futuros": {"alavancagem": cfg["futuros"]["alavancagem"]},
            "custos": cfg["custos"],
            "capital_inicial": cfg["backtest"]["capital_inicial"],
        },
        # Exatamente o que Resultado.resumo() devolve (arredondado como no relatório do Python).
        "resumo": res.resumo(),
        # Mesmas métricas sem arredondar, para comparar com tolerância de 0,01 p.p.
        "metricas_brutas": {
            "capital_final": res.capital_final,
            "retorno_pct": (res.capital_final / res.capital_inicial - 1) * 100,
            "buy_hold_pct": res.buy_hold_pct,
            "operacoes": len(ops),
            "acerto_pct": len(ganhos) / len(ops) * 100 if ops else 0.0,
            "fator_lucro": sum(ganhos) / sum(perdas) if perdas and sum(perdas) > 0 else None,
            "drawdown_max_pct": dd,
            "taxas": res.taxas_pagas,
        },
        "operacoes": [
            {
                "lado": o.lado,
                "entrada_ts": _ts(o.entrada_ts),
                "entrada": o.entrada,
                "qtd": o.qtd,
                "saida_ts": _ts(o.saida_ts),
                "saida": o.saida,
                "motivo": o.motivo,
                "resultado": o.resultado,
            }
            for o in ops
        ],
    }
    gravar_json(caminho, dados)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--saida", type=Path, default=AQUI.parent.parent / "testdata" / "paridade")
    a = ap.parse_args()
    a.saida.mkdir(parents=True, exist_ok=True)

    candles = gerar_candles()
    cab = ["ts", "open", "high", "low", "close", "volume"]
    gravar_csv(a.saida / "candles.csv", cab, [[c["ts"]] + [f"{c[k]:.2f}" for k in cab[1:]] for c in candles])
    df = carregar_csv(a.saida / "candles.csv")

    base = carregar_config(AQUI / "config.yaml")
    est = copy.deepcopy(base["estrategia"])
    est.update(ema_rapida=9, ema_lenta=21, filtro_tendencia=False)
    gravar_sinais(df, est, a.saida / "sinais_ema_9_21.csv")
    gravar_sinais(df, {**est, "filtro_tendencia": True, "ema_tendencia": 200}, a.saida / "sinais_ema_9_21_filtro200.csv")

    # sufixo do arquivo -> take_profit_pct (None = default do config.yaml, sai só no cruzamento)
    variantes = {"": None, "_alvo6": 6.0}
    for sufixo, take_profit in variantes.items():
        for mercado in ("spot", "futuros"):
            cfg = copy.deepcopy(base)
            cfg["mercado"] = mercado
            cfg["estrategia"] = copy.deepcopy(est)
            if take_profit is not None:
                cfg["risco"]["take_profit_pct"] = take_profit
            gravar_backtest(df, cfg, a.saida / f"backtest_{mercado}{sufixo}.json")

    for f in sorted(a.saida.iterdir()):
        print(f"{f.name}: {f.stat().st_size} bytes")


if __name__ == "__main__":
    main()
