"""Robô EMA Cross para Binance.

Uso:
  python main.py backtest                      # testa a estratégia no histórico
  python main.py backtest --csv meus_dados.csv # backtest offline com um CSV
  python main.py paper                         # simula ao vivo, sem enviar ordens
  python main.py real                          # conta demo da Binance (testnet: true)
  python main.py real --confirmo-dinheiro-real # DINHEIRO REAL (testnet: false)
"""
import argparse
import logging
import sys

import pandas as pd

from robo.backtest import rodar_backtest, tabela
from robo.config import RAIZ, carregar_config, carregar_credenciais
from robo.dados import baixar_historico, carregar_csv, criar_exchange, selecionar_pares


def configurar_log():
    (RAIZ / "logs").mkdir(exist_ok=True)
    logging.basicConfig(
        level=logging.INFO,
        format="%(asctime)s %(levelname)s %(message)s",
        handlers=[logging.StreamHandler(), logging.FileHandler(RAIZ / "logs" / "robo.log", encoding="utf-8")],
    )


def cmd_backtest(cfg, args):
    resultados = []
    if args.csv:
        resultados.append(rodar_backtest(carregar_csv(args.csv), cfg, args.csv))
    else:
        ex = criar_exchange(cfg)
        pares = selecionar_pares(ex, cfg)
        dias = args.dias or cfg["backtest"]["dias"]
        print(f"Backtest {cfg['mercado']} | {cfg['timeframe']} | {dias} dias | EMA "
              f"{cfg['estrategia']['ema_rapida']}/{cfg['estrategia']['ema_lenta']} | {len(pares)} pares")
        for s in pares:
            try:
                df = baixar_historico(ex, s, cfg["timeframe"], dias)
                resultados.append(rodar_backtest(df, cfg, s))
            except Exception as e:  # um par com problema não derruba o teste inteiro
                print(f"  {s}: ignorado ({e})")
    t = tabela(resultados)
    pd.set_option("display.width", 140)
    print(t.to_string())
    if len(t) > 1:
        print(f"\nMédia de retorno: {t['retorno_%'].mean():.2f}% | buy&hold médio: {t['buy&hold_%'].mean():.2f}% "
              f"| pares com lucro: {(t['retorno_%'] > 0).sum()}/{len(t)}")
    (RAIZ / "logs").mkdir(exist_ok=True)
    t.to_csv(RAIZ / "logs" / "backtest_resultado.csv")


def cmd_paper(cfg, args):
    from robo.corretoras import CorretoraPaper
    from robo.robo import Robo

    configurar_log()
    ex = criar_exchange(cfg)  # só dados públicos; nenhuma chave é usada
    Robo(cfg, ex, CorretoraPaper(cfg), selecionar_pares(ex, cfg)).rodar()


def cmd_real(cfg, args):
    from robo.corretoras import CorretoraReal
    from robo.robo import Robo

    demo = bool(cfg.get("testnet"))
    if not demo:
        if not args.confirmo_dinheiro_real:
            sys.exit("Modo com DINHEIRO REAL bloqueado. Rode com --confirmo-dinheiro-real "
                     "(ou use testnet: true no config.yaml para a conta demo).")
        resposta = input("ATENÇÃO: ordens reais serão enviadas à Binance. Digite OPERAR para continuar: ")
        if resposta.strip() != "OPERAR":
            sys.exit("Cancelado.")
    cred = carregar_credenciais()
    if not cred:
        sys.exit("Chaves não encontradas. Copie .env.example para .env e preencha BINANCE_API_KEY e BINANCE_API_SECRET.")
    configurar_log()
    ex = criar_exchange(cfg, cred, demo=demo)
    logging.getLogger("robo").warning("Modo %s ativo", "DEMO (dinheiro fictício)" if demo else "REAL")
    Robo(cfg, ex, CorretoraReal(cfg, ex), selecionar_pares(ex, cfg)).rodar()


def main(argv=None):
    ap = argparse.ArgumentParser(description="Robô EMA Cross para Binance")
    ap.add_argument("--config", default=str(RAIZ / "config.yaml"))
    ap.add_argument("--mercado", choices=["spot", "futuros"], help="sobrescreve o config.yaml")
    ap.add_argument("--pares", help="lista separada por vírgula, ex.: BTC/USDT,ETH/USDT")
    ap.add_argument("--timeframe")
    sub = ap.add_subparsers(dest="comando", required=True)
    b = sub.add_parser("backtest")
    b.add_argument("--csv")
    b.add_argument("--dias", type=int)
    sub.add_parser("paper")
    r = sub.add_parser("real")
    r.add_argument("--confirmo-dinheiro-real", action="store_true")
    args = ap.parse_args(argv)

    cfg = carregar_config(args.config)
    if args.mercado:
        cfg["mercado"] = args.mercado
    if args.pares:
        cfg["pares"] = [p.strip().upper() for p in args.pares.split(",")]
    if args.timeframe:
        cfg["timeframe"] = args.timeframe
    {"backtest": cmd_backtest, "paper": cmd_paper, "real": cmd_real}[args.comando](cfg, args)


if __name__ == "__main__":
    main()
