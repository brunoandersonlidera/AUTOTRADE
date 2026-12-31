//! Relógio do servidor: `GET /api/v3/time` (peso 1, resposta `{"serverTime": ms}`; conferido
//! em 30/12/2026). No cliente de futuros, `GET /fapi/v1/time`, com a mesma resposta (R8.D4, a
//! conferir).
//!
//! A Binance aceita um pedido assinado se `timestamp < serverTime + 1 s` e
//! `serverTime − timestamp ≤ recvWindow`. O cliente mede o deslocamento (servidor − local) uma
//! vez, antes do primeiro pedido assinado, e o soma ao relógio local. Um -1021 descarta a
//! medida, que é refeita no pedido assinado seguinte.

use serde::Deserialize;

use crate::http::{ClienteBinance, ErroBinance};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tempo {
    server_time: i64,
}

impl ClienteBinance {
    /// Mede e guarda o deslocamento do relógio, em ms (servidor − local). Toma como instante
    /// local o meio da ida e volta.
    pub fn sincronizar_relogio(&self) -> Result<i64, ErroBinance> {
        let antes = self.agora().timestamp_millis();
        let t: Tempo = self.get(self.produto().caminho_tempo(), &[])?;
        let depois = self.agora().timestamp_millis();
        if t.server_time <= 0 {
            return Err(ErroBinance::RespostaInvalida(format!(
                "serverTime {}",
                t.server_time
            )));
        }
        let meio = antes + (depois - antes) / 2;
        let deslocamento = t.server_time - meio;
        self.guardar_deslocamento(deslocamento);
        Ok(deslocamento)
    }
}
