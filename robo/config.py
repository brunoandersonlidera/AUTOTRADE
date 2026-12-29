import os
from dataclasses import dataclass
from pathlib import Path

import yaml

RAIZ = Path(__file__).resolve().parent.parent


def carregar_config(caminho: str | os.PathLike = RAIZ / "config.yaml") -> dict:
    with open(caminho, encoding="utf-8") as f:
        cfg = yaml.safe_load(f)
    mercado = cfg.get("mercado", "spot")
    if mercado not in ("spot", "futuros"):
        raise ValueError("mercado deve ser 'spot' ou 'futuros'")
    est = cfg["estrategia"]
    if est["ema_rapida"] >= est["ema_lenta"]:
        raise ValueError("ema_rapida deve ser menor que ema_lenta")
    if cfg["risco"]["stop_loss_pct"] <= 0:
        raise ValueError("stop_loss_pct deve ser maior que zero")
    if mercado == "futuros" and not 1 <= cfg["futuros"]["alavancagem"] <= 125:
        raise ValueError("alavancagem inválida")
    return cfg


@dataclass
class Credenciais:
    api_key: str
    api_secret: str


def carregar_credenciais() -> Credenciais | None:
    """Lê as chaves do arquivo .env (nunca do config.yaml)."""
    from dotenv import load_dotenv

    load_dotenv(RAIZ / ".env")
    key, secret = os.getenv("BINANCE_API_KEY", ""), os.getenv("BINANCE_API_SECRET", "")
    if not key or not secret:
        return None
    return Credenciais(key, secret)


def taxa(cfg: dict) -> float:
    c = cfg["custos"]
    pct = c["taxa_futuros_pct"] if cfg["mercado"] == "futuros" else c["taxa_spot_pct"]
    return pct / 100


def alavancagem(cfg: dict) -> float:
    return float(cfg["futuros"]["alavancagem"]) if cfg["mercado"] == "futuros" else 1.0
