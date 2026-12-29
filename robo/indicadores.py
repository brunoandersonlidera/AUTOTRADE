import pandas as pd


def ema(serie: pd.Series, periodo: int) -> pd.Series:
    return serie.ewm(span=periodo, adjust=False, min_periods=periodo).mean()
