"""Laço principal do robô (paper ou real)."""
import logging
import time
from datetime import datetime, timezone

import ccxt

from .corretoras import Corretora
from .dados import ultimos_candles
from .estrategia import COMPRA, VENDA, calcular_sinais, candles_minimos
from .risco import precos_saida, tamanho_posicao

log = logging.getLogger("robo")


class Robo:
    def __init__(self, cfg: dict, ex: ccxt.Exchange, corretora: Corretora, pares: list[str]):
        self.cfg, self.ex, self.corretora, self.pares = cfg, ex, corretora, pares
        self.futuros = cfg["mercado"] == "futuros"

    def _limite_diario_atingido(self, capital: float) -> bool:
        est = self.corretora.estado
        hoje = datetime.now(timezone.utc).date().isoformat()
        if est.get("dia") != hoje or not est.get("capital_inicio_dia"):
            est["dia"], est["capital_inicio_dia"] = hoje, capital
            self.corretora.salvar()
        limite = self.cfg["risco"]["perda_diaria_max_pct"] / 100
        return capital < est["capital_inicio_dia"] * (1 - limite)

    def ciclo(self):
        posicoes = self.corretora.posicoes()
        try:
            tickers = self.ex.fetch_tickers(self.pares)
        except ccxt.BaseError:
            tickers = {s: self.ex.fetch_ticker(s) for s in self.pares}
        precos = {s: float(t["last"]) for s, t in tickers.items() if t.get("last")}

        # 1) stop loss / alvo, checados a cada ciclo
        for s, p in posicoes.items():
            preco = precos.get(s)
            if preco is None:
                continue
            if (p.lado == 1 and preco <= p.stop) or (p.lado == -1 and preco >= p.stop):
                log.info("%s: STOP atingido a %.6g", s, preco)
                self.corretora.fechar(s, preco, "stop")
            elif p.alvo and ((p.lado == 1 and preco >= p.alvo) or (p.lado == -1 and preco <= p.alvo)):
                log.info("%s: ALVO atingido a %.6g", s, preco)
                self.corretora.fechar(s, preco, "alvo")

        capital = self.corretora.capital(precos)
        bloqueado = self._limite_diario_atingido(capital)
        n_min = candles_minimos(self.cfg["estrategia"])

        # 2) sinais em candles recém-fechados
        for s in self.pares:
            df = ultimos_candles(self.ex, s, self.cfg["timeframe"], n_min)
            if len(df) < n_min // 2:
                continue
            ultimo = str(df.index[-1])
            if self.corretora.estado["ultimo_candle"].get(s) == ultimo:
                continue
            self.corretora.estado["ultimo_candle"][s] = ultimo
            self.corretora.salvar()

            linha = calcular_sinais(df, self.cfg["estrategia"]).iloc[-1]
            sinal = int(linha["sinal"])
            if sinal == 0:
                continue
            preco = precos.get(s, float(linha["close"]))
            pos = self.corretora.posicoes().get(s)
            log.info("%s: cruzamento de EMA (%s) a %.6g", s, "alta" if sinal == COMPRA else "baixa", preco)

            if pos and pos.lado == -sinal:
                self.corretora.fechar(s, preco, "cruzamento")
                pos = None
            if pos:
                continue
            quer_long = sinal == COMPRA and bool(linha["permite_long"])
            quer_short = sinal == VENDA and self.futuros and bool(linha["permite_short"])
            if not (quer_long or quer_short):
                continue
            if bloqueado:
                log.warning("Limite de perda diária atingido; nova entrada em %s ignorada", s)
                continue
            if len(self.corretora.posicoes()) >= self.cfg["risco"]["max_posicoes_abertas"]:
                log.info("Máximo de posições abertas atingido; entrada em %s ignorada", s)
                continue
            lado = 1 if quer_long else -1
            qtd = tamanho_posicao(capital, preco, self.cfg)
            stop, alvo = precos_saida(preco, lado, self.cfg)
            p = self.corretora.abrir(s, lado, qtd, preco, stop, alvo)
            if p:
                log.info("%s: ABRIU %s qtd=%.6g preço=%.6g stop=%.6g", s, "LONG" if lado == 1 else "SHORT", p.qtd, p.entrada, p.stop)

        log.info("Capital estimado: %.2f %s | posições abertas: %d", self.corretora.capital(precos),
                 self.cfg["moeda_cotacao"], len(self.corretora.posicoes()))

    def rodar(self):
        intervalo = self.cfg["paper"]["intervalo_segundos"]
        log.info("Robô iniciado: %s, %d pares, timeframe %s, EMA %d/%d", self.cfg["mercado"], len(self.pares),
                 self.cfg["timeframe"], self.cfg["estrategia"]["ema_rapida"], self.cfg["estrategia"]["ema_lenta"])
        while True:
            try:
                self.ciclo()
            except (ccxt.NetworkError, ccxt.ExchangeNotAvailable) as e:
                log.warning("Falha de rede, tentando de novo no próximo ciclo: %s", e)
            except ccxt.BaseError as e:
                log.error("Erro da Binance: %s", e)
            time.sleep(intervalo)
