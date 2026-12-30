//! Migrações versionadas. Cada versão é aplicada uma vez, numa transação `IMMEDIATE`, e fica
//! registrada em `migracoes`. Uma migração publicada não muda: correções entram como versão nova.

use rusqlite::{Connection, TransactionBehavior};

use crate::{ErroArmazenamento, texto};

/// Estados aceitos na coluna `estado` (os textos da SPEC-003).
macro_rules! estados_sql {
    () => {
        "'PREPARADA','EM_ENVIO','ABERTA','PARCIAL','PREENCHIDA','REJEITADA','INCERTA','EM_CONCILIACAO','CANCELADA','EXPIRADA'"
    };
}

/// Estados terminais (nenhuma resposta os reabre, R7).
macro_rules! terminais_sql {
    () => {
        "'PREENCHIDA','REJEITADA','CANCELADA','EXPIRADA'"
    };
}

const V1: &str = concat!(
    "
CREATE TABLE intencoes (
    id              INTEGER PRIMARY KEY,
    decision_id     TEXT NOT NULL UNIQUE,
    venue           TEXT NOT NULL,
    ambiente        TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta           TEXT NOT NULL,
    mercado         TEXT NOT NULL CHECK (mercado IN ('spot','futuros')),
    simbolo         TEXT NOT NULL,
    lado            TEXT NOT NULL CHECK (lado IN ('compra','venda')),
    tipo            TEXT NOT NULL CHECK (tipo IN ('mercado','stop_mercado')),
    disparo         TEXT,
    qtd             TEXT NOT NULL,
    reduzir_apenas  INTEGER NOT NULL CHECK (reduzir_apenas IN (0,1)),
    versao_politica TEXT NOT NULL,
    tipo_id_externo TEXT NOT NULL,
    id_externo      TEXT NOT NULL,
    estado          TEXT NOT NULL CHECK (estado IN (",
    estados_sql!(),
    ")),
    criada_em       TEXT NOT NULL,
    atualizada_em   TEXT NOT NULL,
    UNIQUE (venue, ambiente, conta, mercado, tipo_id_externo, id_externo)
);
CREATE INDEX intencoes_por_estado ON intencoes (estado);

CREATE TRIGGER intencoes_terminal_nao_reabre
BEFORE UPDATE OF estado ON intencoes
WHEN OLD.estado IN (",
    terminais_sql!(),
    ") AND NEW.estado <> OLD.estado
BEGIN SELECT RAISE(ABORT, 'intenção em estado terminal não muda'); END;

CREATE TRIGGER intencoes_campos_imutaveis
BEFORE UPDATE OF id, decision_id, venue, ambiente, conta, mercado, simbolo, lado, tipo, disparo,
    qtd, reduzir_apenas, versao_politica, tipo_id_externo, id_externo, criada_em ON intencoes
BEGIN SELECT RAISE(ABORT, 'campos da intenção são imutáveis'); END;

CREATE TRIGGER intencoes_nao_apaga BEFORE DELETE ON intencoes
BEGIN SELECT RAISE(ABORT, 'intenções não são apagadas'); END;

-- UNIQUE (intencao_id): no máximo um envio por decisão, também no banco.
CREATE TABLE tentativas_envio (
    id           INTEGER PRIMARY KEY,
    intencao_id  INTEGER NOT NULL UNIQUE REFERENCES intencoes (id),
    iniciada_em  TEXT NOT NULL,
    resultado    TEXT CHECK (resultado IN ('ACEITA','REJEITADA','DESCONHECIDO','LIMITE_TAXA')),
    detalhe      TEXT,
    concluida_em TEXT
);

CREATE TRIGGER tentativas_nao_apaga BEFORE DELETE ON tentativas_envio
BEGIN SELECT RAISE(ABORT, 'tentativas de envio não são apagadas'); END;

-- Visão da corretora sobre a ordem de uma intenção (venue, conta e id externo vêm da intenção).
CREATE TABLE ordens (
    id                 INTEGER PRIMARY KEY,
    intencao_id        INTEGER NOT NULL UNIQUE REFERENCES intencoes (id),
    id_ordem_corretora TEXT,
    qtd_executada      TEXT NOT NULL,
    criada_em          TEXT NOT NULL,
    atualizada_em      TEXT NOT NULL
);

CREATE TABLE fills (
    id             INTEGER PRIMARY KEY,
    venue          TEXT NOT NULL,
    ambiente       TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta          TEXT NOT NULL,
    mercado        TEXT NOT NULL CHECK (mercado IN ('spot','futuros')),
    simbolo        TEXT NOT NULL,
    id_negocio     TEXT NOT NULL,
    id_ordem       TEXT NOT NULL,
    id_externo     TEXT NOT NULL,
    lado           TEXT NOT NULL CHECK (lado IN ('compra','venda')),
    qtd            TEXT NOT NULL,
    preco          TEXT NOT NULL,
    comissao       TEXT NOT NULL,
    ativo_comissao TEXT NOT NULL,
    em             TEXT NOT NULL,
    registrado_em  TEXT NOT NULL,
    UNIQUE (venue, ambiente, conta, mercado, simbolo, id_negocio)
);

CREATE TRIGGER fills_imutaveis BEFORE UPDATE ON fills
BEGIN SELECT RAISE(ABORT, 'fills são imutáveis'); END;
CREATE TRIGGER fills_nao_apaga BEFORE DELETE ON fills
BEGIN SELECT RAISE(ABORT, 'fills não são apagados'); END;

CREATE TABLE reservas (
    id            INTEGER PRIMARY KEY,
    intencao_id   INTEGER NOT NULL UNIQUE REFERENCES intencoes (id),
    venue         TEXT NOT NULL,
    ambiente      TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta         TEXT NOT NULL,
    ativo         TEXT NOT NULL,
    valor         TEXT NOT NULL,
    liberado      TEXT NOT NULL DEFAULT '0',
    convertido    TEXT NOT NULL DEFAULT '0',
    estado        TEXT NOT NULL CHECK (estado IN ('ATIVA','LIBERADA','CONVERTIDA')),
    criada_em     TEXT NOT NULL,
    atualizada_em TEXT NOT NULL
);

-- Razão (ledger): só inserções; correção = lançamento de estorno.
CREATE TABLE lancamentos (
    id            INTEGER PRIMARY KEY,
    origem        TEXT NOT NULL,
    fill_id       INTEGER REFERENCES fills (id),
    venue         TEXT NOT NULL,
    ambiente      TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta         TEXT NOT NULL,
    ativo         TEXT NOT NULL,
    motivo        TEXT NOT NULL CHECK (motivo IN ('negocio','taxa','transferencia','ajuste')),
    valor         TEXT NOT NULL,
    registrado_em TEXT NOT NULL,
    estorno_de    INTEGER REFERENCES lancamentos (id),
    UNIQUE (origem, ativo, motivo)
);

CREATE TRIGGER lancamentos_imutaveis BEFORE UPDATE ON lancamentos
BEGIN SELECT RAISE(ABORT, 'lançamentos são imutáveis'); END;
CREATE TRIGGER lancamentos_nao_apaga BEFORE DELETE ON lancamentos
BEGIN SELECT RAISE(ABORT, 'lançamentos não são apagados'); END;

CREATE TABLE cursores (
    chave         TEXT PRIMARY KEY,
    valor         TEXT NOT NULL,
    atualizado_em TEXT NOT NULL
);
"
);

/// R4.D4: histórico das consultas do reconciliador e comandos auditados do operador.
const V2: &str = "
CREATE TABLE consultas_reconciliacao (
    id          INTEGER PRIMARY KEY,
    intencao_id INTEGER NOT NULL REFERENCES intencoes (id),
    resultado   TEXT NOT NULL CHECK (resultado IN ('ACHADA','NAO_ENCONTRADA','FALHOU')),
    detalhe     TEXT,
    em          TEXT NOT NULL
);
CREATE INDEX consultas_por_intencao ON consultas_reconciliacao (intencao_id, id);

CREATE TRIGGER consultas_imutaveis BEFORE UPDATE ON consultas_reconciliacao
BEGIN SELECT RAISE(ABORT, 'consultas são imutáveis'); END;
CREATE TRIGGER consultas_nao_apaga BEFORE DELETE ON consultas_reconciliacao
BEGIN SELECT RAISE(ABORT, 'consultas não são apagadas'); END;

CREATE TABLE comandos_operador (
    id          INTEGER PRIMARY KEY,
    intencao_id INTEGER NOT NULL REFERENCES intencoes (id),
    comando     TEXT NOT NULL CHECK (comando IN ('REJEITAR_EM_CONCILIACAO')),
    autor       TEXT NOT NULL CHECK (length(trim(autor)) > 0),
    motivo      TEXT NOT NULL CHECK (length(trim(motivo)) > 0),
    em          TEXT NOT NULL
);

CREATE TRIGGER comandos_imutaveis BEFORE UPDATE ON comandos_operador
BEGIN SELECT RAISE(ABORT, 'comandos do operador são imutáveis'); END;
CREATE TRIGGER comandos_nao_apaga BEFORE DELETE ON comandos_operador
BEGIN SELECT RAISE(ABORT, 'comandos do operador não são apagados'); END;

-- R13: EM_CONCILIACAO → REJEITADA só com comando do operador registrado.
CREATE TRIGGER conciliacao_rejeita_so_com_comando
BEFORE UPDATE OF estado ON intencoes
WHEN OLD.estado = 'EM_CONCILIACAO' AND NEW.estado = 'REJEITADA'
     AND NOT EXISTS (SELECT 1 FROM comandos_operador
                     WHERE intencao_id = OLD.id AND comando = 'REJEITAR_EM_CONCILIACAO')
BEGIN SELECT RAISE(ABORT, 'EM_CONCILIACAO → REJEITADA exige comando do operador'); END;
";

/// R5.D2: a reserva muda só enquanto `ATIVA` (conversão por fill, encerramento no desfecho);
/// valor e chaves nunca mudam, a encerrada não muda mais e nenhuma é apagada.
const V3: &str = "
CREATE TRIGGER reservas_chaves_imutaveis
BEFORE UPDATE OF intencao_id, venue, ambiente, conta, ativo, valor, criada_em ON reservas
WHEN NEW.intencao_id IS NOT OLD.intencao_id OR NEW.venue IS NOT OLD.venue
     OR NEW.ambiente IS NOT OLD.ambiente OR NEW.conta IS NOT OLD.conta
     OR NEW.ativo IS NOT OLD.ativo OR NEW.valor IS NOT OLD.valor
     OR NEW.criada_em IS NOT OLD.criada_em
BEGIN SELECT RAISE(ABORT, 'valor e chaves da reserva são imutáveis'); END;

CREATE TRIGGER reservas_encerradas_imutaveis BEFORE UPDATE ON reservas
WHEN OLD.estado <> 'ATIVA'
BEGIN SELECT RAISE(ABORT, 'reserva encerrada não muda'); END;

CREATE TRIGGER reservas_nao_apaga BEFORE DELETE ON reservas
BEGIN SELECT RAISE(ABORT, 'reservas não são apagadas'); END;
";

/// R5.D4 (SPEC-002 P7 e P8):
/// - `intencoes.entrada`: 1 para entradas (gravadas por `inserir_entrada*`), 0 para saídas e
///   stops; imutável. Nas intenções gravadas antes, entrada = tem reserva (o emissor só
///   reservava entradas).
/// - `reservas.devolvido`: parte do convertido que voltou ao orçamento com fills de saída. Muda
///   também depois de encerrada a reserva; o resto continua imutável.
/// - `dias_risco`: base da perda diária por venue, ambiente, conta e dia UTC; só inserções.
const V4: &str = "
ALTER TABLE intencoes ADD COLUMN entrada INTEGER NOT NULL DEFAULT 0 CHECK (entrada IN (0, 1));
UPDATE intencoes SET entrada = 1 WHERE id IN (SELECT intencao_id FROM reservas);
CREATE TRIGGER intencoes_entrada_imutavel BEFORE UPDATE OF entrada ON intencoes
BEGIN SELECT RAISE(ABORT, 'campos da intenção são imutáveis'); END;

ALTER TABLE reservas ADD COLUMN devolvido TEXT NOT NULL DEFAULT '0';
DROP TRIGGER reservas_encerradas_imutaveis;
CREATE TRIGGER reservas_encerradas_imutaveis BEFORE UPDATE ON reservas
WHEN OLD.estado <> 'ATIVA'
     AND (NEW.estado IS NOT OLD.estado OR NEW.liberado IS NOT OLD.liberado
          OR NEW.convertido IS NOT OLD.convertido)
BEGIN SELECT RAISE(ABORT, 'reserva encerrada não muda (só a devolução)'); END;

CREATE TABLE dias_risco (
    venue          TEXT NOT NULL,
    ambiente       TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta          TEXT NOT NULL,
    dia            TEXT NOT NULL,
    capital_inicio TEXT NOT NULL,
    gravado_em     TEXT NOT NULL,
    PRIMARY KEY (venue, ambiente, conta, dia)
);
CREATE TRIGGER dias_risco_imutaveis BEFORE UPDATE ON dias_risco
BEGIN SELECT RAISE(ABORT, 'base do dia é imutável'); END;
CREATE TRIGGER dias_risco_nao_apaga BEFORE DELETE ON dias_risco
BEGIN SELECT RAISE(ABORT, 'base do dia não é apagada'); END;
";

/// R7.D1: stop e alvo da posição aberta por uma entrada (gravados na mesma transação da
/// intenção) e o motivo do descarte de `PREPARADA` velha (SPEC-003 R17).
const V5: &str = "
CREATE TABLE protecoes (
    intencao_id INTEGER PRIMARY KEY REFERENCES intencoes (id),
    stop        TEXT NOT NULL,
    alvo        TEXT
);
CREATE TRIGGER protecoes_imutaveis BEFORE UPDATE ON protecoes
BEGIN SELECT RAISE(ABORT, 'proteção é imutável'); END;
CREATE TRIGGER protecoes_nao_apaga BEFORE DELETE ON protecoes
BEGIN SELECT RAISE(ABORT, 'proteção não é apagada'); END;

CREATE TABLE descartes (
    intencao_id INTEGER PRIMARY KEY REFERENCES intencoes (id),
    motivo      TEXT NOT NULL,
    em          TEXT NOT NULL
);
CREATE TRIGGER descartes_imutaveis BEFORE UPDATE ON descartes
BEGIN SELECT RAISE(ABORT, 'descarte é imutável'); END;
CREATE TRIGGER descartes_nao_apaga BEFORE DELETE ON descartes
BEGIN SELECT RAISE(ABORT, 'descarte não é apagado'); END;
";

/// R7.D4: importações de posições do robô Python (`estado/*.json`), uma por venue, ambiente,
/// conta, mercado e arquivo, e as intenções que cada uma criou. Só inserções.
const V6: &str = "
CREATE TABLE importacoes (
    id       INTEGER PRIMARY KEY,
    venue    TEXT NOT NULL,
    ambiente TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta    TEXT NOT NULL,
    mercado  TEXT NOT NULL CHECK (mercado IN ('spot','futuros')),
    arquivo  TEXT NOT NULL CHECK (length(arquivo) > 0),
    sha256   TEXT NOT NULL CHECK (length(sha256) = 64),
    posicoes INTEGER NOT NULL CHECK (posicoes >= 0),
    em       TEXT NOT NULL,
    UNIQUE (venue, ambiente, conta, mercado, arquivo)
);
CREATE TRIGGER importacoes_imutaveis BEFORE UPDATE ON importacoes
BEGIN SELECT RAISE(ABORT, 'importação é imutável'); END;
CREATE TRIGGER importacoes_nao_apaga BEFORE DELETE ON importacoes
BEGIN SELECT RAISE(ABORT, 'importação não é apagada'); END;

CREATE TABLE intencoes_importadas (
    intencao_id   INTEGER PRIMARY KEY REFERENCES intencoes (id),
    importacao_id INTEGER NOT NULL REFERENCES importacoes (id)
);
CREATE TRIGGER intencoes_importadas_imutaveis BEFORE UPDATE ON intencoes_importadas
BEGIN SELECT RAISE(ABORT, 'intenção importada é imutável'); END;
CREATE TRIGGER intencoes_importadas_nao_apaga BEFORE DELETE ON intencoes_importadas
BEGIN SELECT RAISE(ABORT, 'intenção importada não é apagada'); END;
";

/// R7b.D1: negócio repetido (mesma chave) com valores diferentes do gravado. O gravado não
/// muda; cada versão diferente recebida fica registrada uma vez, como alerta.
const V7: &str = "
CREATE TABLE divergencias_fill (
    id             INTEGER PRIMARY KEY,
    fill_id        INTEGER NOT NULL REFERENCES fills (id),
    id_externo     TEXT NOT NULL,
    lado           TEXT NOT NULL CHECK (lado IN ('compra','venda')),
    qtd            TEXT NOT NULL,
    preco          TEXT NOT NULL,
    comissao       TEXT NOT NULL,
    ativo_comissao TEXT NOT NULL,
    registrado_em  TEXT NOT NULL,
    UNIQUE (fill_id, id_externo, lado, qtd, preco, comissao, ativo_comissao)
);
CREATE TRIGGER divergencias_fill_imutaveis BEFORE UPDATE ON divergencias_fill
BEGIN SELECT RAISE(ABORT, 'divergência é imutável'); END;
CREATE TRIGGER divergencias_fill_nao_apaga BEFORE DELETE ON divergencias_fill
BEGIN SELECT RAISE(ABORT, 'divergência não é apagada'); END;
";

/// R7b.D2: liberação, pelo operador, da parte de uma posição do robô vendida fora dele (no site
/// ou no app). Cada liberação diz quanto saiu da posição, quanto voltou ao orçamento e quais
/// fills de venda manual a provam (e quanto de cada). Só inserções.
const V8: &str = "
CREATE TABLE liberacoes (
    id                  INTEGER PRIMARY KEY,
    venue               TEXT NOT NULL,
    ambiente            TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta               TEXT NOT NULL,
    mercado             TEXT NOT NULL CHECK (mercado IN ('spot','futuros')),
    simbolo             TEXT NOT NULL,
    qtd                 TEXT NOT NULL,
    orcamento_devolvido TEXT NOT NULL,
    autor               TEXT NOT NULL CHECK (length(trim(autor)) > 0),
    motivo              TEXT NOT NULL CHECK (length(trim(motivo)) > 0),
    criada_em           TEXT NOT NULL
);
CREATE TRIGGER liberacoes_imutaveis BEFORE UPDATE ON liberacoes
BEGIN SELECT RAISE(ABORT, 'liberação é imutável'); END;
CREATE TRIGGER liberacoes_nao_apaga BEFORE DELETE ON liberacoes
BEGIN SELECT RAISE(ABORT, 'liberação não é apagada'); END;

CREATE TABLE liberacao_fills (
    liberacao_id INTEGER NOT NULL REFERENCES liberacoes (id),
    fill_id      INTEGER NOT NULL REFERENCES fills (id),
    qtd          TEXT NOT NULL,
    PRIMARY KEY (liberacao_id, fill_id)
);
CREATE TRIGGER liberacao_fills_imutaveis BEFORE UPDATE ON liberacao_fills
BEGIN SELECT RAISE(ABORT, 'prova da liberação é imutável'); END;
CREATE TRIGGER liberacao_fills_nao_apaga BEFORE DELETE ON liberacao_fills
BEGIN SELECT RAISE(ABORT, 'prova da liberação não é apagada'); END;
";

/// R8.D2: futuros. O fill guarda o PnL realizado que a corretora informa; o razão ganha os
/// motivos `pnl_realizado` e `funding` (o SQLite não muda um CHECK: a tabela é refeita com os
/// mesmos dados e ids, e a autorreferência `estorno_de` passa a apontar para a tabela nova pelo
/// RENAME); a divergência de fill compara também o PnL (refeita do mesmo jeito, para a chave
/// incluir o PnL). Funding e o vínculo entre a entrada e o stop na corretora são só inserções.
const V9: &str = "
ALTER TABLE fills ADD COLUMN pnl_realizado TEXT NOT NULL DEFAULT '0';

CREATE TABLE lancamentos_v9 (
    id            INTEGER PRIMARY KEY,
    origem        TEXT NOT NULL,
    fill_id       INTEGER REFERENCES fills (id),
    venue         TEXT NOT NULL,
    ambiente      TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta         TEXT NOT NULL,
    ativo         TEXT NOT NULL,
    motivo        TEXT NOT NULL CHECK (motivo IN ('negocio','taxa','transferencia','ajuste',
                                                  'pnl_realizado','funding')),
    valor         TEXT NOT NULL,
    registrado_em TEXT NOT NULL,
    estorno_de    INTEGER REFERENCES lancamentos_v9 (id),
    UNIQUE (origem, ativo, motivo)
);
INSERT INTO lancamentos_v9 (id, origem, fill_id, venue, ambiente, conta, ativo, motivo, valor,
        registrado_em, estorno_de)
    SELECT id, origem, fill_id, venue, ambiente, conta, ativo, motivo, valor, registrado_em,
        estorno_de
    FROM lancamentos ORDER BY id;
DROP TRIGGER lancamentos_imutaveis;
DROP TRIGGER lancamentos_nao_apaga;
DROP TABLE lancamentos;
ALTER TABLE lancamentos_v9 RENAME TO lancamentos;
CREATE TRIGGER lancamentos_imutaveis BEFORE UPDATE ON lancamentos
BEGIN SELECT RAISE(ABORT, 'lançamentos são imutáveis'); END;
CREATE TRIGGER lancamentos_nao_apaga BEFORE DELETE ON lancamentos
BEGIN SELECT RAISE(ABORT, 'lançamentos não são apagados'); END;

CREATE TABLE divergencias_fill_v9 (
    id             INTEGER PRIMARY KEY,
    fill_id        INTEGER NOT NULL REFERENCES fills (id),
    id_externo     TEXT NOT NULL,
    lado           TEXT NOT NULL CHECK (lado IN ('compra','venda')),
    qtd            TEXT NOT NULL,
    preco          TEXT NOT NULL,
    comissao       TEXT NOT NULL,
    ativo_comissao TEXT NOT NULL,
    pnl_realizado  TEXT NOT NULL DEFAULT '0',
    registrado_em  TEXT NOT NULL,
    UNIQUE (fill_id, id_externo, lado, qtd, preco, comissao, ativo_comissao, pnl_realizado)
);
INSERT INTO divergencias_fill_v9 (id, fill_id, id_externo, lado, qtd, preco, comissao,
        ativo_comissao, registrado_em)
    SELECT id, fill_id, id_externo, lado, qtd, preco, comissao, ativo_comissao, registrado_em
    FROM divergencias_fill ORDER BY id;
DROP TRIGGER divergencias_fill_imutaveis;
DROP TRIGGER divergencias_fill_nao_apaga;
DROP TABLE divergencias_fill;
ALTER TABLE divergencias_fill_v9 RENAME TO divergencias_fill;
CREATE TRIGGER divergencias_fill_imutaveis BEFORE UPDATE ON divergencias_fill
BEGIN SELECT RAISE(ABORT, 'divergência é imutável'); END;
CREATE TRIGGER divergencias_fill_nao_apaga BEFORE DELETE ON divergencias_fill
BEGIN SELECT RAISE(ABORT, 'divergência não é apagada'); END;

CREATE TABLE funding (
    id            INTEGER PRIMARY KEY,
    venue         TEXT NOT NULL,
    ambiente      TEXT NOT NULL CHECK (ambiente IN ('demo','producao')),
    conta         TEXT NOT NULL,
    simbolo       TEXT NOT NULL,
    id_externo    TEXT NOT NULL,
    valor         TEXT NOT NULL,
    ativo         TEXT NOT NULL,
    em            TEXT NOT NULL,
    registrado_em TEXT NOT NULL,
    UNIQUE (venue, ambiente, conta, simbolo, em)
);
CREATE TRIGGER funding_imutavel BEFORE UPDATE ON funding
BEGIN SELECT RAISE(ABORT, 'funding é imutável'); END;
CREATE TRIGGER funding_nao_apaga BEFORE DELETE ON funding
BEGIN SELECT RAISE(ABORT, 'funding não é apagado'); END;

CREATE TABLE stops_corretora (
    entrada_id INTEGER PRIMARY KEY REFERENCES intencoes (id),
    stop_id    INTEGER NOT NULL UNIQUE REFERENCES intencoes (id),
    criado_em  TEXT NOT NULL
);
CREATE TRIGGER stops_corretora_imutaveis BEFORE UPDATE ON stops_corretora
BEGIN SELECT RAISE(ABORT, 'vínculo do stop é imutável'); END;
CREATE TRIGGER stops_corretora_nao_apaga BEFORE DELETE ON stops_corretora
BEGIN SELECT RAISE(ABORT, 'vínculo do stop não é apagado'); END;
";

/// R8.D3: cancelamento pelo robô (o stop na corretora, na saída de futuros). No máximo uma
/// tentativa por intenção, como o envio (CLAUDE.md, regra 5): a chave única impede a segunda.
const V10: &str = "
CREATE TABLE tentativas_cancelamento (
    id           INTEGER PRIMARY KEY,
    intencao_id  INTEGER NOT NULL UNIQUE REFERENCES intencoes (id),
    iniciada_em  TEXT NOT NULL,
    resultado    TEXT CHECK (resultado IN ('ACEITA','REJEITADA','DESCONHECIDO','LIMITE_TAXA')),
    detalhe      TEXT,
    concluida_em TEXT
);
CREATE TRIGGER tentativas_cancelamento_nao_apaga BEFORE DELETE ON tentativas_cancelamento
BEGIN SELECT RAISE(ABORT, 'tentativa de cancelamento não é apagada'); END;
CREATE TRIGGER tentativas_cancelamento_concluida_nao_muda
BEFORE UPDATE ON tentativas_cancelamento WHEN OLD.resultado IS NOT NULL
BEGIN SELECT RAISE(ABORT, 'tentativa de cancelamento concluída não muda'); END;
";

/// Migrações em ordem; versões começam em 1 e crescem de 1 em 1.
pub(crate) const MIGRACOES: &[(i64, &str)] = &[
    (1, V1),
    (2, V2),
    (3, V3),
    (4, V4),
    (5, V5),
    (6, V6),
    (7, V7),
    (8, V8),
    (9, V9),
    (10, V10),
];

pub(crate) fn ultima_versao() -> i64 {
    MIGRACOES.last().map_or(0, |(v, _)| *v)
}

pub(crate) fn versao_atual(conn: &Connection) -> Result<i64, ErroArmazenamento> {
    Ok(
        conn.query_row("SELECT COALESCE(MAX(versao), 0) FROM migracoes", [], |r| {
            r.get(0)
        })?,
    )
}

/// Aplica as migrações que faltam. Recusa banco gravado por versão mais nova do programa.
pub(crate) fn migrar(conn: &mut Connection) -> Result<i64, ErroArmazenamento> {
    migrar_ate(conn, ultima_versao())
}

/// Aplica as migrações até `alvo` (os testes usam para montar um banco antigo).
pub(crate) fn migrar_ate(conn: &mut Connection, alvo: i64) -> Result<i64, ErroArmazenamento> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS migracoes (
             versao     INTEGER PRIMARY KEY,
             aplicada_em TEXT NOT NULL
         )",
    )?;
    let conhecida = ultima_versao();
    let banco = versao_atual(conn)?;
    if banco > conhecida {
        return Err(ErroArmazenamento::EsquemaMaisNovo { banco, conhecida });
    }
    for (versao, sql) in MIGRACOES.iter().filter(|(v, _)| *v <= alvo) {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Relido dentro da transação: outro processo pode ter migrado no meio do caminho.
        if versao_atual(&tx)? >= *versao {
            continue;
        }
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO migracoes (versao, aplicada_em) VALUES (?1, ?2)",
            (versao, texto::instante(chrono::Utc::now())),
        )?;
        tx.commit()?;
    }
    versao_atual(conn)
}
