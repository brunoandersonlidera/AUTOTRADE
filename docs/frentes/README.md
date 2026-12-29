# Frentes de trabalho — Marco A (recuperação de ordens)

## Papéis

| Papel | Quem | Faz |
|---|---|---|
| **Dev** | Claude Code no VS Code deste computador | Implementa uma frente por vez, em deltas pequenos |
| **Revisor e tester** | Claude do projeto (claude.ai) | Ordena as frentes, revisa cada delta, roda os testes e aprova ou pede ajuste |
| **Dono** | Lidera Tecnologia | Decide escopo, aprova o que envolve dinheiro real |

## Vocabulário

- **Frente (Fn)**: um bloco de trabalho com objetivo e critério de aceite próprios. Só começa
  depois que a anterior foi aprovada.
- **Delta (Fn.Dm)**: uma mudança pequena e revisável dentro da frente (um commit). Cada delta
  deixa `python -m pytest` verde, exceto o delta que introduz o teste que reproduz a falha,
  que deve falhar de propósito e dizer isso.

## Ciclo de cada delta

```mermaid
sequenceDiagram
    participant Dev as Dev (VS Code)
    participant Pasta as D:\Sites\AUTOTRADE
    participant Rev as Revisor
    Dev->>Pasta: implementa o delta + commit git
    Dev->>Pasta: escreve docs/frentes/entregas/Fn.Dm.md
    Rev->>Pasta: lê a entrega e o código
    Rev->>Rev: roda pytest numa cópia isolada
    Rev->>Pasta: escreve docs/frentes/revisoes/Fn.Dm.md (APROVADO ou AJUSTAR)
    alt AJUSTAR
        Dev->>Pasta: corrige e atualiza a entrega
    else APROVADO
        Dev->>Pasta: segue para o próximo delta
    end
```

Antes de começar um delta, o dev lê `docs/frentes/revisoes/` para ver se há ajuste pendente.
Status de todas as frentes: [STATUS.md](STATUS.md).

## Modelo de entrega (`docs/frentes/entregas/Fn.Dm.md`)

```markdown
# Fn.Dm — título
- Commit: <hash>
- Arquivos alterados: ...
- O que mudou: ...
- Testes novos: nome_do_teste — o que prova
- Saída do pytest: (colar o resumo, ex.: "14 passed")
- Riscos e pendências: ...
- Como desfazer: git revert <hash>
```

## Regras para o dev (além do CLAUDE.md)

1. Uma frente por vez, na ordem de [STATUS.md](STATUS.md). Não pule nem junte frentes.
2. Nada de rede: exchange falsa em todos os testes. Não leia `.env`, não rode `main.py real`.
3. Não mude defaults de risco, `testnet`, nem as travas do modo real.
4. Nenhuma retentativa automática de criação de ordem, em nenhuma camada.
5. Não apague o comportamento atual do paper: os 10 testes originais continuam passando.
6. Cada comportamento novo tem teste que falharia sem ele.
7. Dúvida de escopo: escreva a pergunta na entrega e pare; o revisor responde na revisão.
