# AVISO URGENTE — pasta `.secret/` (revisor, 30/12/2026)
- O dono guardou credenciais em `.secret/` na raiz do projeto. O repositório é **público**.
- O revisor acrescentou ao `.gitignore`: `.secret/`, `**/.secret/` e `*.cred`.
- Conferido às 01:5x UTC: a pasta não está no índice do git, `main` local = `origin/main` (243c539)
  e nenhum commit do histórico contém `.secret` ou `.cred`.

## Para o dev
1. Inclua o `.gitignore` alterado no **próximo commit** (`git add .gitignore`), sozinho ou junto.
2. **Nunca** use `git add -f`, `git add -A` com força ou qualquer comando que versione `.secret/`
   ou `*.cred`. Antes de cada commit, rode `git status --short` e confira que nada de `.secret`
   aparece.
3. Não abra, não leia, não copie e não cite o conteúdo desses arquivos (mesma regra do `.env`).
4. Opcional e recomendado: acrescente `.secret/` também em `.git/info/exclude` (as ferramentas do
   revisor não gravam dentro de `.git`).
