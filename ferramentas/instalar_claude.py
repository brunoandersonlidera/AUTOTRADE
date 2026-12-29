"""Copia agents, skills e settings.json de ferramentas/claude/ para .claude/.

Simula por padrão; use --aplicar para gravar. Nunca sobrescreve arquivo existente.
Uso (na pasta do projeto):
    py -3 ferramentas\\instalar_claude.py
    py -3 ferramentas\\instalar_claude.py --aplicar
"""
import argparse
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
p.add_argument("--aplicar", action="store_true")
a = p.parse_args()

origem = Path(__file__).resolve().parent / "claude"
destino = Path(__file__).resolve().parent.parent / ".claude"
conflito = False
for f in sorted(x for x in origem.rglob("*") if x.is_file()):
    rel = f.relative_to(origem)
    out = destino / rel
    if out.exists():
        igual = out.read_bytes() == f.read_bytes()
        print(("Igual     " if igual else "Conflito  ") + str(rel))
        conflito |= not igual
        continue
    if a.aplicar:
        out.parent.mkdir(parents=True, exist_ok=True)
        with out.open("xb") as h:
            h.write(f.read_bytes())
    print(("Criado    " if a.aplicar else "Previsto  ") + str(rel))
if not a.aplicar:
    print("\nSimulação. Rode de novo com --aplicar para gravar.")
raise SystemExit(2 if conflito else 0)
