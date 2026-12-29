import pandas as pd
import pytest

from robo import corretoras
from robo.backtest import rodar_backtest
from robo.estrategia import COMPRA, VENDA, calcular_sinais
from robo.risco import precos_saida, tamanho_posicao
from tests.conftest import gerar_candles


def test_sinais_alternam_e_batem_com_cruzamento(cfg, candles):
    df = calcular_sinais(candles, cfg["estrategia"])
    sinais = df[df["sinal"] != 0]
    assert len(sinais) > 4
    assert (sinais["sinal"].diff().dropna() != 0).all()  # compra e venda se alternam
    for ts, row in sinais.iterrows():
        i = df.index.get_loc(ts)
        antes, agora = df.iloc[i - 1], df.iloc[i]
        if row["sinal"] == COMPRA:
            assert antes.ema_rapida <= antes.ema_lenta and agora.ema_rapida > agora.ema_lenta
        else:
            assert antes.ema_rapida > antes.ema_lenta and agora.ema_rapida <= agora.ema_lenta


def test_sem_sinal_antes_da_ema_lenta_existir(cfg, candles):
    df = calcular_sinais(candles, cfg["estrategia"])
    assert (df["sinal"].iloc[: cfg["estrategia"]["ema_lenta"]] == 0).all()


def test_tamanho_posicao_respeita_risco_e_teto(cfg):
    cfg["risco"].update(risco_por_operacao_pct=1, stop_loss_pct=2, max_alocacao_por_posicao_pct=100)
    assert tamanho_posicao(1000, 10, cfg) * 10 == pytest.approx(500)  # 1% / 2% = 50% do capital
    cfg["risco"]["max_alocacao_por_posicao_pct"] = 25
    assert tamanho_posicao(1000, 10, cfg) * 10 == pytest.approx(250)


def test_precos_saida(cfg):
    cfg["risco"].update(stop_loss_pct=3, take_profit_pct=6)
    assert precos_saida(100, 1, cfg) == (pytest.approx(97), pytest.approx(106))
    assert precos_saida(100, -1, cfg) == (pytest.approx(103), pytest.approx(94))


def test_backtest_spot_so_compra(cfg, candles):
    r = rodar_backtest(candles, cfg, "SINT")
    assert r.operacoes and all(o.lado == 1 for o in r.operacoes)
    assert r.capital_final == pytest.approx(cfg["backtest"]["capital_inicial"] + sum(o.resultado for o in r.operacoes))
    # entrada acontece na abertura do candle seguinte ao sinal
    df = calcular_sinais(candles, cfg["estrategia"])
    o = r.operacoes[0]
    i = df.index.get_loc(o.entrada_ts)
    assert df["sinal"].iloc[i - 1] == COMPRA


def test_backtest_futuros_opera_vendido(cfg, candles):
    cfg["mercado"] = "futuros"
    r = rodar_backtest(candles, cfg, "SINT")
    assert {o.lado for o in r.operacoes} == {1, -1}


def test_stop_loss_limita_perda(cfg):
    df = gerar_candles(300)
    cfg["risco"]["stop_loss_pct"] = 1.0
    r = rodar_backtest(df, cfg, "SINT")
    for o in r.operacoes:
        if o.motivo == "stop":
            assert o.saida <= o.entrada * 0.99 * 1.0001


def test_paper_abre_e_fecha(cfg, tmp_path, monkeypatch):
    monkeypatch.setattr(corretoras, "PASTA_ESTADO", tmp_path)
    monkeypatch.setattr(corretoras, "PASTA_LOGS", tmp_path)
    c = corretoras.CorretoraPaper(cfg)
    c.abrir("BTC/USDT", 1, 0.01, 50000, 48500, None)
    assert "BTC/USDT" in c.posicoes()
    pnl = c.fechar("BTC/USDT", 51000, "teste")
    assert pnl > 0 and not c.posicoes()
    assert c.capital({}) == pytest.approx(1000 + pnl - 0.01 * 50000 * 1.0005 * 0.001)
    # estado persiste
    assert corretoras.CorretoraPaper(cfg).estado["caixa"] == c.estado["caixa"]


class ExchangeFalsa:
    """Imita o ccxt devolvendo candles sintéticos."""

    def __init__(self, df):
        self.df = df

    def parse_timeframe(self, tf):
        return 3600

    def fetch_ohlcv(self, s, tf, since=None, limit=500):
        d = self.df.iloc[-limit:]
        return [[int(ts.value // 1_000_000), *row] for ts, row in zip(d.index, d[["open", "high", "low", "close", "volume"]].values)]

    def fetch_tickers(self, pares):
        return {s: {"last": float(self.df["close"].iloc[-1])} for s in pares}


def test_robo_paper_abre_posicao_no_cruzamento(cfg, tmp_path, monkeypatch):
    from robo.robo import Robo

    monkeypatch.setattr(corretoras, "PASTA_ESTADO", tmp_path)
    monkeypatch.setattr(corretoras, "PASTA_LOGS", tmp_path)
    df = gerar_candles(600, inicio="2025-01-01")
    sinais = calcular_sinais(df, cfg["estrategia"])
    corte = sinais.index[sinais["sinal"] == COMPRA][1]
    ex = ExchangeFalsa(df.loc[:corte])
    c = corretoras.CorretoraPaper(cfg)
    robo = Robo(cfg, ex, c, ["SINT/USDT"])
    robo.ciclo()
    assert c.posicoes()["SINT/USDT"].lado == 1
    robo.ciclo()  # mesmo candle: não age de novo
    assert len(c.posicoes()) == 1
    # avança até o próximo sinal de venda: spot fecha e não abre short
    venda = sinais.index[(sinais.index > corte) & (sinais["sinal"] == VENDA)][0]
    ex.df = df.loc[:venda]
    robo.ciclo()
    assert not c.posicoes()


def test_modo_real_bloqueado_sem_flag(monkeypatch):
    import main

    monkeypatch.setattr(main, "carregar_config", lambda p: {**__import__("robo.config").config.carregar_config(), "testnet": False})
    with pytest.raises(SystemExit) as e:
        main.main(["real"])
    assert "bloqueado" in str(e.value)
