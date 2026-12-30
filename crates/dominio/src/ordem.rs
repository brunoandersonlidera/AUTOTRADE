//! Intenção de ordem e máquina de estados (SPEC-003).

use std::fmt;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Ambiente, ErroDominio, LadoOrdem, Mercado, Simbolo};

/// Estado local de uma ordem. Texto persistido = nome da SPEC-003 (`EM_ENVIO`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum EstadoOrdem {
    Preparada,
    EmEnvio,
    Aberta,
    Parcial,
    Preenchida,
    Rejeitada,
    Incerta,
    EmConciliacao,
    Cancelada,
    Expirada,
}

/// Resultado de uma transição aceita.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transicao {
    Mudou {
        de: EstadoOrdem,
        para: EstadoOrdem,
    },
    /// Mesmo estado observado de novo (ex.: evento repetido da corretora). Nada a fazer.
    SemMudanca,
}

impl EstadoOrdem {
    pub const TODOS: [EstadoOrdem; 10] = [
        EstadoOrdem::Preparada,
        EstadoOrdem::EmEnvio,
        EstadoOrdem::Aberta,
        EstadoOrdem::Parcial,
        EstadoOrdem::Preenchida,
        EstadoOrdem::Rejeitada,
        EstadoOrdem::Incerta,
        EstadoOrdem::EmConciliacao,
        EstadoOrdem::Cancelada,
        EstadoOrdem::Expirada,
    ];

    /// Texto da SPEC-003 (o mesmo do serde).
    pub fn nome(self) -> &'static str {
        match self {
            EstadoOrdem::Preparada => "PREPARADA",
            EstadoOrdem::EmEnvio => "EM_ENVIO",
            EstadoOrdem::Aberta => "ABERTA",
            EstadoOrdem::Parcial => "PARCIAL",
            EstadoOrdem::Preenchida => "PREENCHIDA",
            EstadoOrdem::Rejeitada => "REJEITADA",
            EstadoOrdem::Incerta => "INCERTA",
            EstadoOrdem::EmConciliacao => "EM_CONCILIACAO",
            EstadoOrdem::Cancelada => "CANCELADA",
            EstadoOrdem::Expirada => "EXPIRADA",
        }
    }

    /// Estados finais: nenhuma resposta (nem atrasada) os reabre.
    pub fn e_terminal(self) -> bool {
        matches!(
            self,
            EstadoOrdem::Preenchida
                | EstadoOrdem::Rejeitada
                | EstadoOrdem::Cancelada
                | EstadoOrdem::Expirada
        )
    }

    /// Tabela de transições permitidas da SPEC-003 (lista em texto, seção "Estados locais";
    /// R13 para a saída de `EM_CONCILIACAO`; R15 para `CANCELADA`/`EXPIRADA` direto de
    /// `EM_ENVIO` e `INCERTA`).
    /// Só mudanças de estado; a repetição do mesmo estado é tratada em [`EstadoOrdem::validar`].
    pub fn pode_ir_para(self, para: EstadoOrdem) -> bool {
        use EstadoOrdem::*;
        matches!(
            (self, para),
            (Preparada, EmEnvio)
                // R17: descarte de intenção velha que nunca foi à rede (o armazenamento exige
                // o motivo e só aceita isso por `descartar_preparada`).
                | (Preparada, Cancelada)
                | (EmEnvio, Aberta | Parcial | Preenchida | Rejeitada | Incerta)
                | (
                    Incerta,
                    Aberta | Parcial | Preenchida | Rejeitada | EmConciliacao
                )
                // R15: a corretora mostrar CANCELED/EXPIRED é prova.
                | (EmEnvio | Incerta, Cancelada | Expirada)
                | (Aberta, Parcial | Preenchida | Cancelada | Expirada)
                | (Parcial, Preenchida | Cancelada | Expirada)
                // R13: encontrar a ordem é prova; REJEITADA só por comando do operador, que
                // o reconciliador exige (o domínio só diz que a transição existe).
                | (
                    EmConciliacao,
                    Aberta | Parcial | Preenchida | Cancelada | Expirada | Rejeitada
                )
        )
    }

    /// Valida a passagem de `self` para `para`.
    ///
    /// - Mudança listada na tabela → `Mudou`.
    /// - Mesmo estado → `SemMudanca`, exceto `PREPARADA` e `EM_ENVIO`: repetir `EM_ENVIO`
    ///   significaria um segundo envio, então é rejeitado.
    /// - Qualquer outra → `TransicaoInvalida`.
    pub fn validar(self, para: EstadoOrdem) -> Result<Transicao, ErroDominio> {
        if self == para && !matches!(self, EstadoOrdem::Preparada | EstadoOrdem::EmEnvio) {
            return Ok(Transicao::SemMudanca);
        }
        if self.pode_ir_para(para) {
            Ok(Transicao::Mudou { de: self, para })
        } else {
            Err(ErroDominio::TransicaoInvalida { de: self, para })
        }
    }
}

impl fmt::Display for EstadoOrdem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.nome())
    }
}

/// Identificador da decisão (único por decisão; a derivação determinística chega na R4.D3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct DecisionId(String);

impl DecisionId {
    pub fn novo(s: impl Into<String>) -> Result<Self, ErroDominio> {
        let s = s.into();
        if (1..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic()) {
            Ok(DecisionId(s))
        } else {
            Err(ErroDominio::ValorInvalido(format!(
                "decision_id inválido: {s:?}"
            )))
        }
    }
    pub fn como_str(&self) -> &str {
        &self.0
    }
}

/// `clientOrderId` enviado à corretora: 1–36 caracteres em `A-Z a-z 0-9 . _ : / -`, a regra
/// `^[\.A-Z\:/a-z0-9_-]{1,36}$` da doc oficial de futuros USDⓈ-M da Binance (conferida em
/// 29/12/2026; a doc do spot não publica regex, só a unicidade entre ordens abertas). Os ids
/// derivados pelo emissor usam só `[a-z0-9-]` (R4.D3).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct ClientOrderId(String);

impl ClientOrderId {
    pub fn novo(s: impl Into<String>) -> Result<Self, ErroDominio> {
        let s = s.into();
        let ok = (1..=36).contains(&s.len())
            && s.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'/' | b'-')
            });
        if ok {
            Ok(ClientOrderId(s))
        } else {
            Err(ErroDominio::ValorInvalido(format!(
                "client_order_id inválido: {s:?}"
            )))
        }
    }
    pub fn como_str(&self) -> &str {
        &self.0
    }
}

/// Tipo de ordem. Ordens limitadas estão fora do escopo da SPEC-003.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum TipoOrdem {
    Mercado,
    /// STOP_MARKET (futuros): dispara a mercado quando o preço atinge `disparo`.
    StopMercado {
        disparo: Decimal,
    },
}

/// Dados para criar uma intenção (evita construtor com muitos argumentos).
#[derive(Debug, Clone)]
pub struct NovaIntencao {
    pub decision_id: DecisionId,
    pub client_order_id: ClientOrderId,
    pub ambiente: Ambiente,
    pub conta: String,
    pub mercado: Mercado,
    pub simbolo: Simbolo,
    pub lado: LadoOrdem,
    pub tipo: TipoOrdem,
    pub qtd: Decimal,
    pub reduzir_apenas: bool,
    pub versao_politica: String,
    pub criada_em: DateTime<Utc>,
}

/// Intenção de ordem (contrato `Intent` da SPEC-004). Nasce em `PREPARADA`; o estado só muda
/// por [`Intencao::transicionar`], que aplica a tabela da SPEC-003.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Intencao {
    decision_id: DecisionId,
    client_order_id: ClientOrderId,
    ambiente: Ambiente,
    conta: String,
    mercado: Mercado,
    simbolo: Simbolo,
    lado: LadoOrdem,
    tipo: TipoOrdem,
    qtd: Decimal,
    reduzir_apenas: bool,
    versao_politica: String,
    criada_em: DateTime<Utc>,
    estado: EstadoOrdem,
}

impl Intencao {
    pub fn nova(n: NovaIntencao) -> Result<Self, ErroDominio> {
        if n.qtd <= Decimal::ZERO {
            return Err(ErroDominio::IntencaoInvalida(
                "quantidade deve ser positiva",
            ));
        }
        if n.conta.trim().is_empty() || n.versao_politica.trim().is_empty() {
            return Err(ErroDominio::IntencaoInvalida(
                "conta e versao_politica são obrigatórias",
            ));
        }
        if let TipoOrdem::StopMercado { disparo } = n.tipo {
            if disparo <= Decimal::ZERO {
                return Err(ErroDominio::IntencaoInvalida(
                    "preço de disparo deve ser positivo",
                ));
            }
            if n.mercado != Mercado::Futuros || !n.reduzir_apenas {
                return Err(ErroDominio::IntencaoInvalida(
                    "stop na corretora só em futuros e com reduzir_apenas",
                ));
            }
        }
        if n.reduzir_apenas && n.mercado == Mercado::Spot {
            return Err(ErroDominio::IntencaoInvalida(
                "reduzir_apenas não existe no spot",
            ));
        }
        Ok(Intencao {
            decision_id: n.decision_id,
            client_order_id: n.client_order_id,
            ambiente: n.ambiente,
            conta: n.conta,
            mercado: n.mercado,
            simbolo: n.simbolo,
            lado: n.lado,
            tipo: n.tipo,
            qtd: n.qtd,
            reduzir_apenas: n.reduzir_apenas,
            versao_politica: n.versao_politica,
            criada_em: n.criada_em,
            estado: EstadoOrdem::Preparada,
        })
    }

    /// Reconstrói uma intenção já persistida, no estado gravado (armazenamento, R4.D2). As
    /// mesmas validações de [`Intencao::nova`] valem.
    pub fn restaurar(n: NovaIntencao, estado: EstadoOrdem) -> Result<Self, ErroDominio> {
        let mut i = Intencao::nova(n)?;
        i.estado = estado;
        Ok(i)
    }

    /// Aplica uma transição. Em erro, o estado não muda.
    pub fn transicionar(&mut self, para: EstadoOrdem) -> Result<Transicao, ErroDominio> {
        let t = self.estado.validar(para)?;
        self.estado = para;
        Ok(t)
    }

    pub fn estado(&self) -> EstadoOrdem {
        self.estado
    }
    pub fn decision_id(&self) -> &DecisionId {
        &self.decision_id
    }
    pub fn client_order_id(&self) -> &ClientOrderId {
        &self.client_order_id
    }
    pub fn ambiente(&self) -> Ambiente {
        self.ambiente
    }
    pub fn conta(&self) -> &str {
        &self.conta
    }
    pub fn mercado(&self) -> Mercado {
        self.mercado
    }
    pub fn simbolo(&self) -> &Simbolo {
        &self.simbolo
    }
    pub fn lado(&self) -> LadoOrdem {
        self.lado
    }
    pub fn tipo(&self) -> TipoOrdem {
        self.tipo
    }
    pub fn qtd(&self) -> Decimal {
        self.qtd
    }
    pub fn reduzir_apenas(&self) -> bool {
        self.reduzir_apenas
    }
    pub fn versao_politica(&self) -> &str {
        &self.versao_politica
    }
    pub fn criada_em(&self) -> DateTime<Utc> {
        self.criada_em
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use EstadoOrdem::*;
    use chrono::TimeZone;

    /// Transições escritas à mão a partir do texto da SPEC-003, independentes de `pode_ir_para`.
    const VALIDAS: [(EstadoOrdem, EstadoOrdem); 17] = [
        (Preparada, EmEnvio),
        (EmEnvio, Aberta),
        (EmEnvio, Parcial),
        (EmEnvio, Preenchida),
        (EmEnvio, Rejeitada),
        (EmEnvio, Incerta),
        (Incerta, Aberta),
        (Incerta, Parcial),
        (Incerta, Preenchida),
        (Incerta, Rejeitada),
        (Incerta, EmConciliacao),
        (Aberta, Parcial),
        (Aberta, Preenchida),
        (Aberta, Cancelada),
        (Aberta, Expirada),
        (Parcial, Preenchida),
        (Parcial, Cancelada),
    ];
    // (Parcial, Expirada) também está no texto da SPEC-003 ("ABERTA/PARCIAL → ... EXPIRADA").
    // EM_CONCILIACAO → ...: SPEC-003 R13 (R4.D1). EM_ENVIO/INCERTA → CANCELADA/EXPIRADA: R15.
    // PREPARADA → CANCELADA: R17 (descarte de intenção velha; decisão do revisor na R5.D3).
    const VALIDAS_EXTRA: [(EstadoOrdem, EstadoOrdem); 12] = [
        (Preparada, Cancelada),
        (Parcial, Expirada),
        (EmConciliacao, Aberta),
        (EmConciliacao, Parcial),
        (EmConciliacao, Preenchida),
        (EmConciliacao, Cancelada),
        (EmConciliacao, Expirada),
        (EmConciliacao, Rejeitada),
        (EmEnvio, Cancelada),
        (EmEnvio, Expirada),
        (Incerta, Cancelada),
        (Incerta, Expirada),
    ];

    fn e_valida(de: EstadoOrdem, para: EstadoOrdem) -> bool {
        VALIDAS.contains(&(de, para)) || VALIDAS_EXTRA.contains(&(de, para))
    }

    #[test]
    fn todas_as_transicoes_validas_sao_aceitas() {
        for (de, para) in VALIDAS.iter().chain(VALIDAS_EXTRA.iter()).copied() {
            assert!(
                de.pode_ir_para(para),
                "{de} -> {para} deveria ser permitida"
            );
            assert_eq!(de.validar(para).unwrap(), Transicao::Mudou { de, para });
        }
    }

    #[test]
    fn todo_par_fora_da_tabela_e_rejeitado() {
        // Varredura completa dos 10 × 10 pares (inclui os auto-laços).
        let mut rejeitadas = 0;
        for de in EstadoOrdem::TODOS {
            for para in EstadoOrdem::TODOS {
                assert_eq!(de.pode_ir_para(para), e_valida(de, para), "{de} -> {para}");
                if !e_valida(de, para) {
                    rejeitadas += 1;
                }
            }
        }
        assert_eq!(rejeitadas, 100 - 29);
    }

    #[test]
    fn transicoes_invalidas_importantes() {
        let casos = [
            (
                Preparada,
                Aberta,
                "pular EM_ENVIO (nada persistido antes da rede)",
            ),
            (Incerta, EmEnvio, "reenviar depois de timeout"),
            (Rejeitada, EmEnvio, "reenviar depois de rejeição"),
            (
                Preenchida,
                Aberta,
                "resposta atrasada reabrindo ordem terminal",
            ),
            (Cancelada, Parcial, "fill reabrindo ordem cancelada"),
            (EmEnvio, Preparada, "voltar para trás"),
            (
                EmConciliacao,
                EmEnvio,
                "reenviar a partir da conciliação (R13)",
            ),
            (EmConciliacao, Incerta, "voltar da conciliação para INCERTA"),
            (EmConciliacao, Preparada, "recriar a partir da conciliação"),
            (Expirada, Cancelada, "terminal para terminal"),
        ];
        for (de, para, motivo) in casos {
            assert_eq!(
                de.validar(para),
                Err(ErroDominio::TransicaoInvalida { de, para }),
                "{motivo}"
            );
        }
    }

    #[test]
    fn repetir_em_envio_e_rejeitado_e_repetir_estado_observado_e_neutro() {
        assert!(
            EmEnvio.validar(EmEnvio).is_err(),
            "EM_ENVIO repetido = segundo envio"
        );
        assert!(Preparada.validar(Preparada).is_err());
        for e in [
            Aberta,
            Parcial,
            Preenchida,
            Rejeitada,
            Incerta,
            EmConciliacao,
            Cancelada,
            Expirada,
        ] {
            assert_eq!(e.validar(e).unwrap(), Transicao::SemMudanca, "{e}");
        }
    }

    #[test]
    fn terminais() {
        let terminais: Vec<_> = EstadoOrdem::TODOS
            .into_iter()
            .filter(|e| e.e_terminal())
            .collect();
        assert_eq!(terminais, vec![Preenchida, Rejeitada, Cancelada, Expirada]);
        for t in terminais {
            for para in EstadoOrdem::TODOS {
                assert!(
                    !t.pode_ir_para(para),
                    "{t} é terminal e não pode ir para {para}"
                );
            }
        }
    }

    #[test]
    fn nomes_persistidos_iguais_a_spec() {
        for e in EstadoOrdem::TODOS {
            assert_eq!(
                serde_json::to_string(&e).unwrap(),
                format!("\"{}\"", e.nome())
            );
            assert_eq!(
                serde_json::from_str::<EstadoOrdem>(&format!("\"{}\"", e.nome())).unwrap(),
                e
            );
        }
        assert_eq!(EmConciliacao.to_string(), "EM_CONCILIACAO");
    }

    fn nova(
        mercado: Mercado,
        tipo: TipoOrdem,
        reduzir: bool,
        qtd: &str,
    ) -> Result<Intencao, ErroDominio> {
        Intencao::nova(NovaIntencao {
            decision_id: DecisionId::novo("demo:conta1:spot:BTC/USDT:2026-01-01T01:00:00Z:compra")
                .unwrap(),
            client_order_id: ClientOrderId::novo("lat-0123456789abcdef").unwrap(),
            ambiente: Ambiente::Demo,
            conta: "conta1".into(),
            mercado,
            simbolo: "BTC/USDT".parse().unwrap(),
            lado: LadoOrdem::Compra,
            tipo,
            qtd: qtd.parse().unwrap(),
            reduzir_apenas: reduzir,
            versao_politica: "ema-cross-1".into(),
            criada_em: Utc.with_ymd_and_hms(2026, 1, 1, 1, 0, 0).unwrap(),
        })
    }

    #[test]
    fn intencao_nasce_preparada_e_segue_a_tabela() {
        let mut i = nova(Mercado::Spot, TipoOrdem::Mercado, false, "0.01").unwrap();
        assert_eq!(i.estado(), Preparada);
        i.transicionar(EmEnvio).unwrap();
        i.transicionar(Incerta).unwrap();
        // transição inválida não altera o estado
        assert!(i.transicionar(EmEnvio).is_err());
        assert_eq!(i.estado(), Incerta);
        i.transicionar(Preenchida).unwrap();
        assert_eq!(i.transicionar(Preenchida).unwrap(), Transicao::SemMudanca);
        assert!(i.transicionar(Aberta).is_err());
        assert_eq!(i.estado(), Preenchida);
    }

    #[test]
    fn em_conciliacao_sai_para_o_estado_encontrado_r13() {
        for para in [Aberta, Parcial, Preenchida, Cancelada, Expirada, Rejeitada] {
            assert!(EmConciliacao.pode_ir_para(para), "{para}");
        }
        assert!(EmConciliacao.validar(EmEnvio).is_err());
        assert_eq!(
            EmConciliacao.validar(EmConciliacao).unwrap(),
            Transicao::SemMudanca
        );
        let mut i = nova(Mercado::Spot, TipoOrdem::Mercado, false, "0.01").unwrap();
        for e in [EmEnvio, Incerta, EmConciliacao, Preenchida] {
            i.transicionar(e).unwrap();
        }
        assert_eq!(i.estado(), Preenchida);
    }

    #[test]
    fn restaurar_mantem_estado_e_valida() {
        let base = nova(Mercado::Spot, TipoOrdem::Mercado, false, "0.01").unwrap();
        let n = NovaIntencao {
            decision_id: base.decision_id().clone(),
            client_order_id: base.client_order_id().clone(),
            ambiente: base.ambiente(),
            conta: base.conta().to_owned(),
            mercado: base.mercado(),
            simbolo: base.simbolo().clone(),
            lado: base.lado(),
            tipo: base.tipo(),
            qtd: base.qtd(),
            reduzir_apenas: false,
            versao_politica: base.versao_politica().to_owned(),
            criada_em: base.criada_em(),
        };
        let r = Intencao::restaurar(n.clone(), Incerta).unwrap();
        assert_eq!(r.estado(), Incerta);
        assert!(
            Intencao::restaurar(
                NovaIntencao {
                    qtd: Decimal::ZERO,
                    ..n
                },
                Incerta
            )
            .is_err()
        );
    }

    #[test]
    fn intencao_invalida() {
        assert!(nova(Mercado::Spot, TipoOrdem::Mercado, false, "0").is_err());
        assert!(
            nova(Mercado::Spot, TipoOrdem::Mercado, true, "1").is_err(),
            "reduce-only no spot"
        );
        let stop = TipoOrdem::StopMercado {
            disparo: "97".parse().unwrap(),
        };
        assert!(
            nova(Mercado::Spot, stop, false, "1").is_err(),
            "stop na corretora no spot"
        );
        assert!(
            nova(Mercado::Futuros, stop, false, "1").is_err(),
            "stop sem reduce-only"
        );
        assert!(nova(Mercado::Futuros, stop, true, "1").is_ok());
        let zero = TipoOrdem::StopMercado {
            disparo: Decimal::ZERO,
        };
        assert!(nova(Mercado::Futuros, zero, true, "1").is_err());
    }

    #[test]
    fn ids() {
        assert!(DecisionId::novo("").is_err());
        assert!(DecisionId::novo("com espaço").is_err());
        assert!(ClientOrderId::novo("").is_err());
        assert!(ClientOrderId::novo("a".repeat(37)).is_err());
        assert!(ClientOrderId::novo("a".repeat(36)).is_ok());
        assert!(ClientOrderId::novo("ç").is_err());
    }
}
