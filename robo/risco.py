def tamanho_posicao(capital: float, preco: float, cfg: dict) -> float:
    """Quantidade (em moeda base) para que, se o stop for atingido, a perda seja
    ~risco_por_operacao_pct do capital, limitada por max_alocacao_por_posicao_pct
    (multiplicada pela alavancagem em futuros)."""
    from .config import alavancagem

    r = cfg["risco"]
    stop = r["stop_loss_pct"] / 100
    risco_valor = capital * r["risco_por_operacao_pct"] / 100
    nocional = risco_valor / stop
    teto = capital * r["max_alocacao_por_posicao_pct"] / 100 * alavancagem(cfg)
    nocional = min(nocional, teto)
    return max(nocional / preco, 0.0)


def precos_saida(preco_entrada: float, lado: int, cfg: dict) -> tuple[float, float | None]:
    r = cfg["risco"]
    stop = preco_entrada * (1 - lado * r["stop_loss_pct"] / 100)
    tp = None
    if r.get("take_profit_pct"):
        tp = preco_entrada * (1 + lado * r["take_profit_pct"] / 100)
    return stop, tp
