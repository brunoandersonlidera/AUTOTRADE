import copy
import sys
from pathlib import Path

import numpy as np
import pandas as pd
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from robo.config import carregar_config  # noqa: E402


@pytest.fixture
def cfg():
    return copy.deepcopy(carregar_config())


def gerar_candles(n=600, seed=1, inicio="2026-01-01"):
    """Preço sintético com ondas de tendência + ruído."""
    rng = np.random.default_rng(seed)
    t = np.arange(n)
    close = 100 * np.exp(0.15 * np.sin(t / 40) + np.cumsum(rng.normal(0, 0.004, n)))
    open_ = np.r_[close[0], close[:-1]]
    high = np.maximum(open_, close) * (1 + rng.uniform(0, 0.003, n))
    low = np.minimum(open_, close) * (1 - rng.uniform(0, 0.003, n))
    idx = pd.date_range(inicio, periods=n, freq="1h", tz="UTC")
    return pd.DataFrame({"open": open_, "high": high, "low": low, "close": close, "volume": 1.0}, index=idx)


@pytest.fixture
def candles():
    return gerar_candles()
