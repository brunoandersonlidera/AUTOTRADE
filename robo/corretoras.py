"""Corretoras: simulada (paper) e real. As duas guardam as posições abertas pelo
robô em estado/*.json, para o robô retomar após reiniciar. O robô só administra
posições que ele mesmo abriu."""
import csv
import json
import logging
from dataclasses import asdict, dataclass
from datetime import datetime, timezone

import ccxt

from .config import RAIZ, alavancagem, taxa

log = logging.getLogger("robo")
PASTA_ESTADO = RAIZ / "estado"
PASTA_LOGS = RAIZ / "logs"


@dataclass
class Posicao:
    simbolo: str
    lado: int          # 1 comprado, -1 vendido
    qtd: float
    entrada: float
    stop: float
    alvo: float | None
    aberta_em: str


def _agora() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def registrar_operacao(modo: str, simbolo: str, acao: str, lado: int, qtd: float, preco: float, motivo: str, pnl: float | None = None):
    PASTA_LOGS.mkdir(exist_ok=True)
    arq = PASTA_LOGS / f"operacoes_{modo}.csv"
    novo = not arq.exists()
    with open(arq, "a", newline="", encoding="utf-8") as f:
        w = csv.writer(f)
        if novo:
            w.writerow(["quando", "par", "acao", "lado", "qtd", "preco", "motivo", "resultado"])
        w.writerow([_agora(), simbolo, acao, "long" if lado == 1 else "short", f"{qtd:.8f}", f"{preco:.8f}", motivo, "" if pnl is None else f"{pnl:.4f}"])


class Corretora:
    modo = "base"

    def __init__(self, cfg: dict):
        self.cfg = cfg
        PASTA_ESTADO.mkdir(exist_ok=True)
        self.arq_estado = PASTA_ESTADO / f"{self.modo}_{cfg['mercado']}.json"
        self.estado = self._ler_estado()

    # ---- estado persistido ----
    def _estado_inicial(self) -> dict:
        return {"posicoes": {}, "dia": "", "capital_inicio_dia": None, "ultimo_candle": {}}

    def _ler_estado(self) -> dict:
        if self.arq_estado.exists():
            return json.loads(self.arq_estado.read_text(encoding="utf-8"))
        return self._estado_inicial()

    def salvar(self):
        tmp = self.arq_estado.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.estado, indent=2, ensure_ascii=False), encoding="utf-8")
        tmp.replace(self.arq_estado)

    def posicoes(self) -> dict[str, Posicao]:
        return {s: Posicao(**p) for s, p in self.estado["posicoes"].items()}

    def _guardar_posicao(self, p: Posicao | None, simbolo: str):
        if p is None:
            self.estado["posicoes"].pop(simbolo, None)
        else:
            self.estado["posicoes"][simbolo] = asdict(p)
        self.salvar()

    # ---- interface ----
    def capital(self, precos: dict[str, float]) -> float:
        raise NotImplementedError

    def abrir(self, simbolo: str, lado: int, qtd: float, preco_ref: float, stop: float, alvo: float | None) -> Posicao | None:
        raise NotImplementedError

    def fechar(self, simbolo: str, preco_ref: float, motivo: str) -> float | None:
        raise NotImplementedError


class CorretoraPaper(Corretora):
    """Simula ordens a mercado com preços reais, taxas e slippage. Não envia nada à Binance."""
    modo = "paper"

    def _estado_inicial(self) -> dict:
        e = super()._estado_inicial()
        e["caixa"] = float(self.cfg["paper"]["capital_inicial"])
        return e

    def capital(self, precos):
        total = self.estado["caixa"]
        for p in self.posicoes().values():
            preco = precos.get(p.simbolo, p.entrada)
            total += p.lado * p.qtd * (preco - p.entrada)
        return total

    def abrir(self, simbolo, lado, qtd, preco_ref, stop, alvo):
        slip = self.cfg["custos"]["slippage_pct"] / 100
        preco = preco_ref * (1 + lado * slip)
        self.estado["caixa"] -= qtd * preco * taxa(self.cfg)
        p = Posicao(simbolo, lado, qtd, preco, stop, alvo, _agora())
        self._guardar_posicao(p, simbolo)
        registrar_operacao(self.modo, simbolo, "abrir", lado, qtd, preco, "cruzamento EMA")
        return p

    def fechar(self, simbolo, preco_ref, motivo):
        p = self.posicoes()[simbolo]
        slip = self.cfg["custos"]["slippage_pct"] / 100
        preco = preco_ref * (1 - p.lado * slip)
        pnl = p.lado * p.qtd * (preco - p.entrada) - p.qtd * preco * taxa(self.cfg)
        self.estado["caixa"] += pnl
        self._guardar_posicao(None, simbolo)
        registrar_operacao(self.modo, simbolo, "fechar", p.lado, p.qtd, preco, motivo, pnl)
        return pnl


class CorretoraReal(Corretora):
    """Envia ordens a mercado de verdade (ou para a conta demo, se testnet: true)."""
    modo = "real"

    def __init__(self, cfg: dict, ex: ccxt.Exchange):
        self.ex = ex
        self.futuros = cfg["mercado"] == "futuros"
        self.quote = cfg["moeda_cotacao"]
        self._configurados: set[str] = set()
        if cfg.get("testnet"):
            self.modo = "demo"
        super().__init__(cfg)
        ex.load_markets()

    def capital(self, precos):
        saldo = self.ex.fetch_balance()
        if self.futuros:
            return float(saldo["total"].get(self.quote, 0) or 0)
        total = float(saldo["free"].get(self.quote, 0) or 0)
        for p in self.posicoes().values():
            total += p.qtd * precos.get(p.simbolo, p.entrada)
        return total

    def _preparar_futuros(self, simbolo):
        if simbolo in self._configurados:
            return
        try:
            self.ex.set_margin_mode(self.cfg["futuros"]["modo_margem"], simbolo)
        except ccxt.BaseError as e:  # já está no modo pedido, por exemplo
            log.debug("set_margin_mode %s: %s", simbolo, e)
        self.ex.set_leverage(int(alavancagem(self.cfg)), simbolo)
        self._configurados.add(simbolo)

    def _qtd_valida(self, simbolo, qtd, preco) -> float:
        m = self.ex.market(simbolo)
        qtd = float(self.ex.amount_to_precision(simbolo, qtd))
        min_qtd = (m["limits"]["amount"] or {}).get("min") or 0
        min_custo = (m["limits"]["cost"] or {}).get("min") or 0
        if qtd < min_qtd or qtd * preco < min_custo:
            log.warning("%s: quantidade %.8f abaixo do mínimo da Binance; ordem ignorada", simbolo, qtd)
            return 0.0
        return qtd

    def abrir(self, simbolo, lado, qtd, preco_ref, stop, alvo):
        if self.futuros:
            self._preparar_futuros(simbolo)
        elif lado != 1:
            return None
        qtd = self._qtd_valida(simbolo, qtd, preco_ref)
        if qtd <= 0:
            return None
        lado_ordem = "buy" if lado == 1 else "sell"
        ordem = self.ex.create_order(simbolo, "market", lado_ordem, qtd)
        preco = float(ordem.get("average") or ordem.get("price") or preco_ref)
        executado = float(ordem.get("filled") or qtd)
        if not self.futuros:
            # no spot a taxa pode ser descontada na própria moeda comprada
            for fee in ordem.get("fees") or ([ordem["fee"]] if ordem.get("fee") else []):
                if fee and fee.get("currency") == self.ex.market(simbolo)["base"]:
                    executado -= float(fee.get("cost") or 0)
        p = Posicao(simbolo, lado, executado, preco, stop, alvo, _agora())
        self._guardar_posicao(p, simbolo)
        registrar_operacao(self.modo, simbolo, "abrir", lado, executado, preco, "cruzamento EMA")
        if self.futuros and self.cfg["futuros"].get("stop_na_corretora"):
            self._enviar_stop(p)
        return p

    def _enviar_stop(self, p: Posicao):
        lado = "sell" if p.lado == 1 else "buy"
        try:
            self.ex.create_order(
                p.simbolo, "STOP_MARKET", lado, p.qtd, None,
                {"stopPrice": self.ex.price_to_precision(p.simbolo, p.stop), "reduceOnly": True},
            )
        except ccxt.BaseError as e:
            log.warning("%s: não consegui enviar o stop à corretora (%s); o stop segue monitorado pelo robô", p.simbolo, e)

    def fechar(self, simbolo, preco_ref, motivo):
        p = self.posicoes()[simbolo]
        lado = "sell" if p.lado == 1 else "buy"
        if self.futuros:
            try:
                self.ex.cancel_all_orders(simbolo)
            except ccxt.BaseError as e:
                log.debug("cancel_all_orders %s: %s", simbolo, e)
            aberta = [x for x in self.ex.fetch_positions([simbolo]) if float(x.get("contracts") or 0) > 0]
            if not aberta:
                # o stop enviado à corretora já fechou a posição
                log.info("%s: posição já encerrada na corretora (stop executado)", simbolo)
                self._guardar_posicao(None, simbolo)
                registrar_operacao(self.modo, simbolo, "fechar", p.lado, p.qtd, p.stop, "stop na corretora")
                return None
            qtd = float(self.ex.amount_to_precision(simbolo, p.qtd))
            ordem = self.ex.create_order(simbolo, "market", lado, qtd, None, {"reduceOnly": True})
        else:
            base = self.ex.market(simbolo)["base"]
            livre = float(self.ex.fetch_balance()["free"].get(base, 0) or 0)
            qtd = float(self.ex.amount_to_precision(simbolo, min(p.qtd, livre)))
            if qtd <= 0:
                log.warning("%s: sem saldo de %s para vender; removendo posição do controle", simbolo, base)
                self._guardar_posicao(None, simbolo)
                return None
            ordem = self.ex.create_order(simbolo, "market", lado, qtd)
        preco = float(ordem.get("average") or ordem.get("price") or preco_ref)
        pnl = p.lado * qtd * (preco - p.entrada) - qtd * preco * taxa(self.cfg)
        self._guardar_posicao(None, simbolo)
        registrar_operacao(self.modo, simbolo, "fechar", p.lado, qtd, preco, motivo, pnl)
        return pnl
