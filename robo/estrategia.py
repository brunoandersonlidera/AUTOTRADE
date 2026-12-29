"""Estratégia EMA Cross.

Sinal de COMPRA quando a EMA rápida cruza a lenta para cima; sinal de VENDA quando
cruza para baixo. O sinal só vale em candle FECHADO e é executado na abertura do
candle seguinte, para não "olhar o futuro".
"""
import pandas as pd

from .indicadores import ema

COMPRA, VENDA, NADA = 1, -1, 0


def calcular_sinais(df: pd.DataFrame, cfg_estrategia: dict) -> pd.DataFrame:
    df = df.copy()
    rapida, lenta = cfg_estrategia["ema_rapida"], cfg_estrategia["ema_lenta"]
    df["ema_rapida"] = ema(df["close"], rapida)
    df["ema_lenta"] = ema(df["close"], lenta)

    acima = df["ema_rapida"] > df["ema_lenta"]
    acima_antes = acima.shift(1, fill_value=False)
    validos = df["ema_lenta"].notna() & df["ema_lenta"].shift(1).notna()
    cruzou_cima = acima & ~acima_antes & validos
    cruzou_baixo = ~acima & acima_antes & validos

    df["sinal"] = NADA
    df.loc[cruzou_cima, "sinal"] = COMPRA
    df.loc[cruzou_baixo, "sinal"] = VENDA

    # Filtro de tendência só restringe ENTRADAS; a saída no cruzamento contrário continua.
    df["permite_long"] = True
    df["permite_short"] = True
    if cfg_estrategia.get("filtro_tendencia"):
        df["ema_tendencia"] = ema(df["close"], cfg_estrategia["ema_tendencia"])
        df["permite_long"] = df["close"] > df["ema_tendencia"]
        df["permite_short"] = df["close"] < df["ema_tendencia"]
    return df


def candles_minimos(cfg_estrategia: dict) -> int:
    """Candles buscados a cada ciclo. A EMA precisa de bastante histórico para
    convergir ao mesmo valor do gráfico (e do backtest); janelas curtas perdem cruzamentos."""
    n = max(250, cfg_estrategia["ema_lenta"] * 10)
    if cfg_estrategia.get("filtro_tendencia"):
        n = max(n, cfg_estrategia["ema_tendencia"] * 5)
    return min(n, 1000)
