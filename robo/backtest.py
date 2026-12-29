"""Backtest candle a candle da estratégia EMA Cross.

Regras de execução (iguais às do robô ao vivo):
- o sinal é lido no fechamento do candle e executado na ABERTURA do próximo;
- stop loss / take profit são checados dentro de cada candle pela máxima/mínima;
  se ambos forem tocados no mesmo candle, assume-se o stop (conservador);
- spot só opera comprado; futuros operam comprado e vendido (vira a mão no cruzamento);
- taxas e slippage são cobrados na entrada e na saída.
Limitações: não considera funding de futuros nem liquidação (alavancagem baixa + stop
deixam a liquidação bem distante do stop).
"""
from dataclasses import dataclass, field

import pandas as pd

from .config import taxa
from .estrategia import COMPRA, VENDA, calcular_sinais
from .risco import precos_saida, tamanho_posicao


@dataclass
class Operacao:
    lado: int
    entrada_ts: pd.Timestamp
    entrada: float
    qtd: float
    saida_ts: pd.Timestamp | None = None
    saida: float | None = None
    motivo: str = ""
    resultado: float = 0.0


@dataclass
class Resultado:
    simbolo: str
    capital_inicial: float
    capital_final: float
    operacoes: list[Operacao] = field(default_factory=list)
    curva: pd.Series | None = None
    buy_hold_pct: float = 0.0
    taxas_pagas: float = 0.0

    def resumo(self) -> dict:
        ops = self.operacoes
        ganhos = [o.resultado for o in ops if o.resultado > 0]
        perdas = [-o.resultado for o in ops if o.resultado <= 0]
        dd = 0.0
        if self.curva is not None and len(self.curva):
            dd = float(((self.curva / self.curva.cummax()) - 1).min() * 100)
        return {
            "par": self.simbolo,
            "retorno_%": round((self.capital_final / self.capital_inicial - 1) * 100, 2),
            "buy&hold_%": round(self.buy_hold_pct, 2),
            "operacoes": len(ops),
            "acerto_%": round(len(ganhos) / len(ops) * 100, 1) if ops else 0.0,
            "fator_lucro": round(sum(ganhos) / sum(perdas), 2) if perdas and sum(perdas) > 0 else None,
            "drawdown_max_%": round(dd, 2),
            "taxas": round(self.taxas_pagas, 2),
        }


def rodar_backtest(df: pd.DataFrame, cfg: dict, simbolo: str = "?") -> Resultado:
    df = calcular_sinais(df, cfg["estrategia"])
    futuros = cfg["mercado"] == "futuros"
    fee, slip = taxa(cfg), cfg["custos"]["slippage_pct"] / 100
    capital = float(cfg["backtest"]["capital_inicial"])
    res = Resultado(simbolo, capital, capital)

    pos: Operacao | None = None
    stop = tp = None
    curva = []

    def fechar(ts, preco_bruto, motivo):
        nonlocal capital, pos
        preco = preco_bruto * (1 - pos.lado * slip)
        custo = pos.qtd * preco * fee
        pnl = pos.lado * pos.qtd * (preco - pos.entrada) - custo
        capital += pnl
        res.taxas_pagas += custo
        pos.saida_ts, pos.saida, pos.motivo = ts, preco, motivo
        pos.resultado += pnl
        res.operacoes.append(pos)
        pos = None

    def abrir(ts, lado, preco_bruto):
        nonlocal capital, pos, stop, tp
        preco = preco_bruto * (1 + lado * slip)
        qtd = tamanho_posicao(capital, preco, cfg)
        if qtd <= 0:
            return
        custo = qtd * preco * fee
        capital -= custo
        res.taxas_pagas += custo
        pos = Operacao(lado, ts, preco, qtd, resultado=-custo)
        stop, tp = precos_saida(preco, lado, cfg)

    idx = df.index
    for i in range(1, len(df)):
        ts, linha, ant = idx[i], df.iloc[i], df.iloc[i - 1]
        sinal = ant["sinal"]

        # 1) execução do sinal do candle anterior na abertura deste
        if pos is not None and sinal == -pos.lado:
            fechar(ts, linha["open"], "cruzamento")
        if pos is None:
            if sinal == COMPRA and ant["permite_long"]:
                abrir(ts, 1, linha["open"])
            elif sinal == VENDA and futuros and ant["permite_short"]:
                abrir(ts, -1, linha["open"])

        # 2) stop loss / take profit dentro do candle
        if pos is not None:
            if pos.lado == 1:
                if linha["low"] <= stop:
                    fechar(ts, min(linha["open"], stop), "stop")
                elif tp and linha["high"] >= tp:
                    fechar(ts, max(linha["open"], tp), "alvo")
            else:
                if linha["high"] >= stop:
                    fechar(ts, max(linha["open"], stop), "stop")
                elif tp and linha["low"] <= tp:
                    fechar(ts, min(linha["open"], tp), "alvo")

        aberto = pos.lado * pos.qtd * (linha["close"] - pos.entrada) if pos else 0.0
        curva.append(capital + aberto)

    if pos is not None:
        fechar(idx[-1], df["close"].iloc[-1], "fim do teste")
        curva[-1] = capital

    res.capital_final = capital
    res.curva = pd.Series(curva, index=idx[1:])
    res.buy_hold_pct = (df["close"].iloc[-1] / df["open"].iloc[1] - 1) * 100 if len(df) > 1 else 0.0
    return res


def tabela(resultados: list[Resultado]) -> pd.DataFrame:
    return pd.DataFrame([r.resumo() for r in resultados]).set_index("par")
