# Publicar o histórico no GitHub (G0)

Repositório: https://github.com/brunoandersonlidera/AUTOTRADE

## G0.D1 — verificar segredos e enviar

1. **Histórico sem segredos** (rodar na raiz, PowerShell):
   ```powershell
   git status --short                                   # deve estar limpo
   git log --all --name-only --format= | Sort-Object -Unique | Select-String -Pattern '(^|/)\.env$|settings\.local|\.pem$|\.key$'
   git ls-files | Select-String -Pattern '^(\.venv|target|estado|logs|dados)/'
   git grep -I -n -E "BINANCE_API_(KEY|SECRET)=.+|X-MBX-APIKEY: *[A-Za-z0-9]{20,}|[A-Fa-f0-9]{64}" $(git rev-list --all) -- . ':!testdata' ':!docs/frentes/entregas'
   ```
   Os três primeiros não podem listar nada. No último, só são aceitáveis linhas de documentação
   ou exemplo sem valor real (registre-as na entrega). Os hashes SHA-256 de `testdata/` e das
   entregas estão excluídos de propósito.
2. **Ligar o remoto sem sobrescrever nada**:
   ```powershell
   git remote add origin https://github.com/brunoandersonlidera/AUTOTRADE.git
   git branch -M main
   git ls-remote origin
   ```
   - Se `ls-remote` não listar nada: `git push -u origin main`.
   - Se listar algum branch (o repositório já tem conteúdo, ex.: README ou licença criados no
     GitHub): **pare**, não use `--force` nem `pull --rebase`, e registre na entrega o que existe.
     O revisor e o dono decidem como juntar.
3. Escreva `docs/frentes/entregas/G0.D1.md` com a saída dos comandos e o hash enviado.

O push usa a credencial do GitHub do próprio computador (Git Credential Manager). Se pedir
login, quem faz é o dono, no navegador; o dev não digita senha nem token.

## Situação do remoto (conferida pelo revisor em 29/12/2026, 23h34 UTC)

O repositório **já tem conteúdo**: um commit `9696d4e Initial commit` criado pelo GitHub, com
`README.md` (2 linhas), `.gitignore` (modelo Rust) e `LICENSE` (**MIT**). Está **público**.

**Decisão do dono (29/12/2026): o repositório fica PÚBLICO e com licença MIT.** Mantenha o
`LICENSE` do remoto e troque no `Cargo.toml` `license = "LicenseRef-Proprietario"` por
`license = "MIT"`. Como tudo fica visível para qualquer pessoa, a verificação de segredos do
passo 1 é obrigatória antes do push. Procedimento:

```powershell
git remote add origin https://github.com/brunoandersonlidera/AUTOTRADE.git   # se ainda não existir
git fetch origin
git merge origin/main --allow-unrelated-histories --no-ff -m "Junta o histórico local ao repositório do GitHub"
```

Conflitos esperados e como resolver:
- `README.md`: fique com a versão local inteira.
- `.gitignore`: fique com a versão local e acrescente do remoto só o que faltar
  (`**/*.rs.bk`, `*.pdb`, `**/mutants.out*/`, `rustc-ice-*.txt`).
- `LICENSE`: conforme a decisão do dono. Se for tirar o MIT, remova com `git rm LICENSE` neste
  merge. Se for manter, troque `license = "LicenseRef-Proprietario"` por `license = "MIT"` no
  `Cargo.toml`.

Depois rode fmt, clippy, `cargo test` e o pytest da referência, e então `git push -u origin main`
(sem `--force`). Registre tudo em `docs/frentes/entregas/G0.D1.md`.
