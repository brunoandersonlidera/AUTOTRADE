"""Reorganiza docs/ nas pastas pedidas pelo dono (30/12/2026).

Rodar na raiz do repositório, com a árvore limpa:  py -3 -I docs/frentes/pedidos/reorganizar_docs.py
Faz `git mv`, corrige links Markdown relativos e caminhos citados em texto, e cria os README
das pastas novas. Não mexe em docs/frentes/ (só links), docs/lidera-auto-trade/ (pacote do
dono, usado por instalar.py e pelas skills lidera-trade-*), referencia/ nem crates/.
Idempotente: se já rodou, não faz nada.
"""
import os, re, subprocess, sys
from pathlib import Path

RAIZ = Path.cwd()
if not (RAIZ / "Cargo.toml").exists() or not (RAIZ / "docs").is_dir():
    sys.exit("rode na raiz do repositório")

MOVER = {
    "docs/arquitetura.md": "docs/architecture/arquitetura.md",
    "docs/fluxogramas.md": "docs/architecture/fluxogramas.md",
    "docs/estrategia-ema-cross.md": "docs/architecture/estrategia-ema-cross.md",
    "docs/risco.md": "docs/architecture/risco.md",
    "docs/adr/0001-python-ccxt.md": "docs/decisions/0001-python-ccxt.md",
    "docs/adr/0002-estado-em-json.md": "docs/decisions/0002-estado-em-json.md",
    "docs/adr/0003-reescrita-em-rust.md": "docs/decisions/0003-reescrita-em-rust.md",
    "docs/operacao.md": "docs/runbooks/operacao.md",
    "docs/roadmap.md": "docs/roteiros/roadmap.md",
}
for f in sorted((RAIZ / "specs").glob("*.md")) if (RAIZ / "specs").is_dir() else []:
    MOVER[f"specs/{f.name}"] = f"docs/specs/{f.name}"
PASTAS = {"docs/adr/": "docs/decisions/", "specs/": "docs/specs/"}

pendentes = {a: n for a, n in MOVER.items() if (RAIZ / a).exists()}
if not pendentes:
    print("nada a mover: já reorganizado")
    sys.exit(0)
if subprocess.run(["git", "status", "--porcelain", "--untracked-files=no"], capture_output=True, text=True).stdout.strip():
    sys.exit("árvore com mudanças: faça commit antes")

for a, n in pendentes.items():
    (RAIZ / n).parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["git", "mv", a, n], check=True)

def novo(rel_raiz):
    """Caminho novo de um caminho (relativo à raiz) que pode ter sido movido."""
    if rel_raiz in MOVER:
        return MOVER[rel_raiz]
    for a, n in PASTAS.items():
        if rel_raiz + "/" == a or rel_raiz == a:
            return n.rstrip("/") + ("/" if rel_raiz.endswith("/") else "")
    return rel_raiz

INVERSO = {n: a for a, n in MOVER.items()}
LINK = re.compile(r"(\]\()([^)\s#]+)(#[^)\s]*)?(\))")

def arquivos_md():
    saida = subprocess.run(["git", "ls-files", "*.md"], capture_output=True, text=True).stdout
    return [p for p in saida.split() if not p.startswith(("referencia/", "target/"))]

# 1) Links Markdown relativos, resolvidos a partir da posição antiga do arquivo.
for p in arquivos_md():
    antigo = INVERSO.get(p, p)
    texto = (RAIZ / p).read_text(encoding="utf-8")
    def troca(m):
        alvo = m.group(2)
        if re.match(r"^[a-z]+:", alvo) or alvo.startswith("/"):
            return m.group(0)
        barra = alvo.endswith("/")
        abs_antigo = os.path.normpath(os.path.join(os.path.dirname(antigo), alvo)).replace("\\", "/")
        abs_novo = novo(abs_antigo + ("/" if barra else ""))
        rel = os.path.relpath(abs_novo, os.path.dirname(p) or ".").replace("\\", "/")
        if barra and not rel.endswith("/"):
            rel += "/"
        return m.group(1) + rel + (m.group(3) or "") + m.group(4)
    novo_texto = LINK.sub(troca, texto)
    if novo_texto != texto:
        (RAIZ / p).write_text(novo_texto, encoding="utf-8", newline="\n")

# 2) Caminhos citados em texto (fora de links), nos arquivos vivos.
#    Histórico (docs/frentes/entregas, docs/frentes/revisoes, RETOMADA) fica como foi escrito.
TEXTO = [(a, n) for a, n in MOVER.items()] + [("docs/adr/", "docs/decisions/")]
VIVOS = [p for p in arquivos_md() + ["instalar.py"]
         if not p.startswith(("docs/frentes/entregas/", "docs/frentes/revisoes/",
                              "docs/lidera-auto-trade/", ".claude/skills/lidera-trade-"))
         and (RAIZ / p).exists()]
for p in VIVOS:
    texto = (RAIZ / p).read_text(encoding="utf-8")
    novo_texto = texto
    for a, n in TEXTO:
        novo_texto = re.sub(r"(?<![\w./-])" + re.escape(a), n, novo_texto)
    if novo_texto != texto:
        (RAIZ / p).write_text(novo_texto, encoding="utf-8", newline="\n")

# 2b) Árvore do README da raiz.
r = RAIZ / "README.md"
t = r.read_text(encoding="utf-8")
t = t.replace("docs/                     documentação, diagramas, ADRs, roteiro e frentes de trabalho\nspecs/                    especificações SPEC-001 a SPEC-005\n",
              "docs/                     documentação: architecture, decisions, specs (SPEC-001 a 006), runbooks,\n                          roteiros, security, privacy, evidence, research, inputs, ux e frentes\n")
r.write_text(t, encoding="utf-8", newline="\n")

# 3) README das pastas novas sem conteúdo ainda.
LEIAME = {
    "docs/evidence/README.md": "# Evidências\n\nSaídas de testes, backtests, paridade e mutações que provam uma afirmação.\nCada arquivo diz o commit, o comando e a data. Hoje as evidências de cada delta estão nas\nrevisões em [../frentes/revisoes/](../frentes/revisoes/).\n\nNunca grave aqui chave, assinatura, saldo de conta real ou dado pessoal.\n",
    "docs/inputs/README.md": "# Insumos\n\nMaterial recebido de fora do código: guias, pacotes, pedidos do dono.\n\n- Pacote Lidera Auto Trade: [../lidera-auto-trade/](../lidera-auto-trade/). Fica onde está porque\n  `instalar.py` e as skills `lidera-trade-*` usam esse caminho.\n",
    "docs/privacy/README.md": "# Privacidade\n\nO que o projeto guarda sobre pessoas e como protege.\n\n- O repositório é público (MIT): nenhum dado pessoal, e-mail real, chave ou credencial entra nele.\n  Commits usam o e-mail noreply do GitHub.\n- Credenciais ficam em `.env` e `.secret/`, fora do git (`.gitignore`).\n- A plataforma web para clientes da Lidera vai exigir LGPD (base legal, retenção, exclusão).\n  O desenho entra aqui antes de qualquer dado de cliente.\n",
    "docs/research/README.md": "# Pesquisa\n\nEstudos que ainda não viraram decisão ou spec: comparação de corretoras, redes Web3,\nestratégias e indicadores. Quando uma pesquisa vira decisão, ela vai para\n[../decisions/](../decisions/) ou para uma spec em [../specs/](../specs/).\n",
    "docs/security/README.md": "# Segurança\n\nRegras que valem para todo o projeto (detalhe em `CLAUDE.md`):\n\n- Chaves só no `.env`; nunca ler, imprimir, copiar ou pedir. Credenciais de outros serviços\n  ficam em `.secret/`, fora do git.\n- A chave de trade da Binance não tem permissão de saque. Saque usa chave separada\n  (SPEC-006, regras T1–T7, propostas).\n- O padrão é a conta demo (`testnet = true`). Dinheiro real exige `testnet = false`,\n  `--confirmo-dinheiro-real` e digitar `OPERAR`.\n- Nenhuma nova tentativa automática de criar ou cancelar ordem.\n- Revisão de segurança: agent `auditor-seguranca` em `ferramentas/claude/agents/`.\n- Como agir num incidente: [../runbooks/operacao.md](../runbooks/operacao.md).\n",
    "docs/ux/README.md": "# Experiência do usuário\n\nTelas, fluxos e textos da CLI e da futura plataforma web (painel da Lidera e dos clientes,\ncarteiras Web3). Protótipos e decisões de leiaute entram aqui.\n",
    "docs/architecture/README.md": "# Arquitetura\n\nComo o robô funciona: componentes, fluxogramas, estratégia e risco. A arquitetura do código\nRust está na [SPEC-005](../specs/SPEC-005-arquitetura-rust.md).\n",
    "docs/decisions/README.md": "# Decisões (ADR)\n\nUma decisão por arquivo, numerada, com contexto, opções e consequência.\n\n- [0001](0001-python-ccxt.md) — Python + ccxt (substituída pela 0003)\n- [0002](0002-estado-em-json.md) — Estado em JSON (substituída pelo SQLite da R4)\n- [0003](0003-reescrita-em-rust.md) — Reescrita em Rust; Python vira referência\n",
    "docs/runbooks/README.md": "# Runbooks\n\nPassos para operar o robô e agir em incidentes.\n\n- [operacao.md](operacao.md) — como rodar, chaves, incidentes\n- Publicar no GitHub: [../frentes/PUBLICAR-GITHUB.md](../frentes/PUBLICAR-GITHUB.md)\n",
    "docs/roteiros/README.md": "# Roteiros\n\nPlanos e sequência do trabalho.\n\n- [roadmap.md](roadmap.md) — marcos A a D\n- Frentes da reescrita em Rust: [../frentes/frentes-rust.md](../frentes/frentes-rust.md) e\n  [../frentes/STATUS.md](../frentes/STATUS.md)\n",
}
for p, t in LEIAME.items():
    if not (RAIZ / p).exists():
        (RAIZ / p).parent.mkdir(parents=True, exist_ok=True)
        (RAIZ / p).write_text(t, encoding="utf-8", newline="\n")
        subprocess.run(["git", "add", p], check=True)

# 4) Índice de docs/.
(RAIZ / "docs/README.md").write_text("""# Documentação — Lidera Auto Trade

| Pasta | O que tem |
|---|---|
| [architecture/](architecture/) | Arquitetura, fluxogramas, estratégia EMA Cross, regras de risco |
| [decisions/](decisions/) | Decisões de arquitetura (ADR 0001 a 0003) |
| [specs/](specs/) | Especificações SPEC-001 a SPEC-006 |
| [runbooks/](runbooks/) | Como rodar e agir em incidentes |
| [roteiros/](roteiros/) | Roadmap (marcos A a D) |
| [security/](security/) | Regras de segurança, chaves e travas de dinheiro real |
| [privacy/](privacy/) | Dados pessoais e repositório público |
| [evidence/](evidence/) | Evidências de testes, paridade e mutações |
| [research/](research/) | Estudos que ainda não viraram decisão |
| [inputs/](inputs/) | Insumos de fora: pacote Lidera Auto Trade |
| [ux/](ux/) | Telas e fluxos da CLI e da plataforma web |
| [frentes/](frentes/) | Trabalho em andamento: STATUS, frentes, entregas do dev e revisões |
| [lidera-auto-trade/](lidera-auto-trade/) | Pacote do dono (guia, RETOMADA, cenários); não mover |

As SPEC-001 a 004 descrevem comportamento e valem para o Rust; onde citam arquivos `robo/*.py`,
isso é a referência Python.

Os diagramas usam **Mermaid**, que o GitHub e o VS Code (extensão Markdown Preview Mermaid
Support) mostram como figura.
""", encoding="utf-8", newline="\n")

# 5) Conferência: todo link relativo resolve.
quebrados = []
for p in arquivos_md():
    for m in LINK.finditer((RAIZ / p).read_text(encoding="utf-8")):
        alvo = m.group(2)
        if re.match(r"^[a-z]+:", alvo) or alvo.startswith("/"):
            continue
        if not (RAIZ / os.path.dirname(p) / alvo).exists():
            quebrados.append(f"{p}: {alvo}")
subprocess.run(["git", "add", "-A", "docs", "specs", "README.md", "CLAUDE.md", ".claude", "ferramentas", "instalar.py"], check=False)
print(f"movidos: {len(pendentes)}")
if quebrados:
    print("LINKS QUEBRADOS:\n" + "\n".join(quebrados))
    sys.exit(1)
print("links ok")
