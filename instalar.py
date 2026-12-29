from pathlib import Path
import argparse
p=argparse.ArgumentParser(description="Instalação local Lidera 1.0.0")
p.add_argument("projeto",type=Path)
p.add_argument("--aplicar",action="store_true")
a=p.parse_args()
base=Path(__file__).resolve().parent
dest=a.projeto.resolve(strict=True)
if not dest.is_dir(): p.error("Indique uma pasta de projeto")
items=[(f,f.relative_to(base)) for f in sorted((base/".claude/skills").glob("lidera-trade-*/SKILL.md"))]
items += [(f,Path("docs/lidera-auto-trade")/f.name) for f in [base/"GUIA-LIDERA-AUTO-TRADE.md",base/"cenarios.py"]]
conflict=False
for f,rel in items:
 out=dest/rel
 if out.resolve()!=out or out.exists():
  if not out.is_symlink() and out.resolve()==out and out.is_file() and out.read_bytes()==f.read_bytes(): print("Igual",rel)
  else: print("Conflito preservado",rel);conflict=True
  continue
 if a.aplicar:
  out.parent.mkdir(exist_ok=True,parents=True)
  with out.open("xb") as h: h.write(f.read_bytes())
 print("Criado" if a.aplicar else "Previsto",rel)
raise SystemExit(2 if conflict else 0)
