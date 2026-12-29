"""Conexão com a Binance via ccxt, download de candles e seleção de pares."""
import time
from pathlib import Path

import ccxt
import pandas as pd

from .config import RAIZ, Credenciais

PASTA_DADOS = RAIZ / "dados"
# Stablecoins e tokens alavancados ficam fora da seleção automática.
EXCLUIR_BASES = {"USDC", "FDUSD", "TUSD", "BUSD", "DAI", "USDP", "EUR", "USDE", "PAXG", "XUSD", "USD1", "BFUSD"}
EXCLUIR_SUFIXOS = ("UP", "DOWN", "BULL", "BEAR")


def criar_exchange(cfg: dict, cred: Credenciais | None = None, demo: bool = False) -> ccxt.Exchange:
    classe = ccxt.binanceusdm if cfg["mercado"] == "futuros" else ccxt.binance
    params = {"enableRateLimit": True}
    if cred:
        params.update(apiKey=cred.api_key, secret=cred.api_secret)
    ex = classe(params)
    if demo:
        ex.enable_demo_trading(True)  # demo.binance.com: dinheiro fictício
    return ex


def simbolo_mercado(par: str, cfg: dict) -> str:
    """'BTC/USDT' -> 'BTC/USDT:USDT' em futuros (contrato perpétuo USDⓈ-M)."""
    if cfg["mercado"] == "futuros" and ":" not in par:
        return f"{par}:{par.split('/')[1]}"
    return par


def selecionar_pares(ex: ccxt.Exchange, cfg: dict) -> list[str]:
    if cfg["pares"] != "auto":
        return [simbolo_mercado(p, cfg) for p in cfg["pares"]]
    ex.load_markets()
    cot = cfg["moeda_cotacao"]
    tipo = "swap" if cfg["mercado"] == "futuros" else "spot"
    candidatos = [
        s for s, m in ex.markets.items()
        if m.get("active") and m.get("type") == tipo and m.get("quote") == cot
        and m.get("base") not in EXCLUIR_BASES
        and not any(m["base"].endswith(x) and m["base"] != x for x in EXCLUIR_SUFIXOS)
    ]
    tickers = ex.fetch_tickers(candidatos)
    ordenados = sorted(tickers.values(), key=lambda t: t.get("quoteVolume") or 0, reverse=True)
    return [t["symbol"] for t in ordenados[: cfg["auto_top_n"]]]


def _para_df(linhas: list) -> pd.DataFrame:
    df = pd.DataFrame(linhas, columns=["ts", "open", "high", "low", "close", "volume"])
    df["ts"] = pd.to_datetime(df["ts"], unit="ms", utc=True)
    return df.drop_duplicates("ts").set_index("ts").sort_index().astype(float)


def baixar_historico(ex: ccxt.Exchange, simbolo: str, timeframe: str, dias: int, usar_cache: bool = True) -> pd.DataFrame:
    """Baixa candles paginando a API e guarda cache em CSV na pasta dados/."""
    PASTA_DADOS.mkdir(exist_ok=True)
    nome = f"{ex.id}_{simbolo.replace('/', '-').replace(':', '_')}_{timeframe}_{dias}d.csv"
    cache = PASTA_DADOS / nome
    if usar_cache and cache.exists() and time.time() - cache.stat().st_mtime < 3600:
        return carregar_csv(cache)

    tf_ms = ex.parse_timeframe(timeframe) * 1000
    desde = ex.milliseconds() - dias * 86_400_000
    linhas: list = []
    while desde < ex.milliseconds():
        lote = ex.fetch_ohlcv(simbolo, timeframe, since=desde, limit=1000)
        if not lote:
            break
        linhas += lote
        desde = lote[-1][0] + tf_ms
        if len(lote) < 2:
            break
    df = remover_candle_aberto(_para_df(linhas), tf_ms)
    df.to_csv(cache)
    return df


def ultimos_candles(ex: ccxt.Exchange, simbolo: str, timeframe: str, quantidade: int) -> pd.DataFrame:
    tf_ms = ex.parse_timeframe(timeframe) * 1000
    lote = ex.fetch_ohlcv(simbolo, timeframe, limit=min(quantidade + 1, 1000))
    return remover_candle_aberto(_para_df(lote), tf_ms)


def remover_candle_aberto(df: pd.DataFrame, tf_ms: int) -> pd.DataFrame:
    """Descarta o candle que ainda está se formando (decisões só em candle fechado)."""
    agora = pd.Timestamp.now(tz="UTC")
    fechados = df.index + pd.Timedelta(milliseconds=tf_ms) <= agora
    return df[fechados]


def carregar_csv(caminho: str | Path) -> pd.DataFrame:
    """CSV com colunas ts, open, high, low, close, volume (ts em ISO ou milissegundos)."""
    df = pd.read_csv(caminho)
    col_ts = "ts" if "ts" in df.columns else df.columns[0]
    ts = df[col_ts]
    df["ts"] = pd.to_datetime(ts, unit="ms", utc=True) if pd.api.types.is_numeric_dtype(ts) else pd.to_datetime(ts, utc=True)
    return df.set_index("ts")[["open", "high", "low", "close", "volume"]].astype(float).sort_index()
