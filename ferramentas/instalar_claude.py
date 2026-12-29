"""Copia agents, skills e settings.json de ferramentas/claude/ para .claude/.

Simula por padrão; use --aplicar para gravar. Sem --atualizar, nunca sobrescreve arquivo existente.
Com --atualizar, substitui apenas os arquivos que existem em ferramentas/claude/ (as skills
lidera-trade-* e qualquer outro arquivo seu em .claude/ não são tocados), guardando cópia .bak.
Uso (na pasta do projeto):
    py -3 ferramentas\\instalar_claude.py
    py -3 ferramentas\\instalar_claude.py --aplicar --atualizar
"""
import argparse
import shutil
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
p.add_argument("--aplicar", action="store_true", help="grava de verdade")
p.add_argument("--atualizar", action="store_true", help="substitui versões antigas destes arquivos")
a = p.parse_args()

origem = Path(__file__).resolve().parent / "claude"
destino = Path(__file__).resolve().parent.parent / ".claude"
conflito = False
for f in sorted(x for x in origem.rglob("*") if x.is_file()):
    rel = f.relative_to(origem)
    out = destino / rel
    if out.exists():
        if out.read_bytes() == f.read_bytes():
            print("Igual       " + str(rel))
            continue
        if not a.atualizar:
            print("Conflito    " + str(rel) + "  (use --atualizar)")
            conflito = True
            continue
        if a.aplicar:
            shutil.copy2(out, out.with_name(out.name + ".bak"))
            out.write_bytes(f.read_bytes())
        print(("Atualizado  " if a.aplicar else "Atualizaria ") + str(rel))
        continue
    if a.aplicar:
        out.parent.mkdir(parents=True, exist_ok=True)
        with out.open("xb") as h:
            h.write(f.read_bytes())
    print(("Criado      " if a.aplicar else "Previsto    ") + str(rel))
if not a.aplicar:
    print("\nSimulação. Rode de novo com --aplicar para gravar.")
raise SystemExit(2 if conflito else 0)
