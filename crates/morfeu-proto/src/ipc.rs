//! Protocolo IPC entre `morfeu-api` e `morfeu-worker` (ARCHITECTURE §4.2).
//!
//! Uma mensagem por linha de JSON, sobre socket Unix. Cada linha é um [`Envelope`].

use std::collections::BTreeMap;

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use crate::io::Output;
use crate::state::ChannelState;

/// Versão do protocolo IPC (campo `v`).
pub const IPC_PROTOCOL_VERSION: u16 = 1;

/// Tamanho máximo de uma linha (proteção contra memória ilimitada).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Envelope de toda mensagem.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope<T> {
    /// Versão do protocolo.
    pub v: u16,
    /// Correlação de comando e resposta; ausente em eventos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Conteúdo.
    #[serde(flatten)]
    pub body: T,
}

impl<T> Envelope<T> {
    /// Envelope na versão atual.
    pub fn new(id: Option<String>, body: T) -> Self {
        Self {
            v: IPC_PROTOCOL_VERSION,
            id,
            body,
        }
    }
}

/// Comandos da API para o worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Verificação de vida (a cada 2 s).
    Ping,
    /// Adiciona uma saída a quente.
    AddOutput {
        /// Saída (com `id`).
        output: Output,
        /// Segredos da saída (`output:<id>.srt.passphrase`, `output:<id>.biss.key`…): o
        /// worker só recebeu os da partida, e uma saída nova ou trocada traz os seus.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        secrets: BTreeMap<String, String>,
    },
    /// Remove uma saída a quente.
    RemoveOutput {
        /// Identificador da saída.
        output_id: String,
    },
    /// Atualiza uma saída a quente.
    UpdateOutput {
        /// Saída (com `id`).
        output: Output,
        /// Segredos da saída (`output:<id>.srt.passphrase`, `output:<id>.biss.key`…): o
        /// worker só recebeu os da partida, e uma saída nova ou trocada traz os seus.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        secrets: BTreeMap<String, String>,
    },
    /// Liga ou desliga uma saída sem removê-la.
    SetOutputEnabled {
        /// Identificador.
        output_id: String,
        /// Ligada.
        enabled: bool,
    },
    /// Insere um splice SCTE-35.
    Splice {
        /// `out` ou `in`.
        direction: SpliceDirection,
        /// Duração do break em ms (só `out`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
        /// `splice_event_id`.
        event_id: u32,
        /// Antecedência do corte em ms (0 = imediato). Padrão do worker: 4000.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preroll_ms: Option<u32>,
        /// Volta automática ao fim da duração. Padrão: `scte.auto_return` do canal.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_return: Option<bool>,
    },
    /// Troca, a quente, o tempo sem closed caption para o alarme `CC_AUSENTE`
    /// (0 = sinal sem legenda: não alarma e fecha o alarme aberto).
    SetCaptionsAlarm {
        /// Segundos (0 = desligado).
        absence_alarm_s: u32,
    },
    /// Encerra o pipeline de forma limpa.
    Shutdown,
    /// **Só em modo emulação:** simula a presença ou a perda da entrada (testes da troca para slate).
    EmulateInput {
        /// Entrada presente.
        present: bool,
    },
    /// **Só em modo emulação:** liga ou desliga a legenda de teste (alarme `CC_AUSENTE`).
    EmulateCaptions {
        /// Legenda presente.
        present: bool,
    },
    /// **Só em modo emulação:** silencia o tom de teste de todas as faixas (alarme
    /// `AUDIO_SILENCIO`).
    EmulateAudio {
        /// Áudio presente.
        present: bool,
    },
}

/// Direção do splice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpliceDirection {
    /// Saída para o break.
    Out,
    /// Retorno ao programa.
    In,
}

/// Resposta do worker a um comando (mesmo `id`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// Resposta ao `ping`.
    Pong,
    /// Comando aplicado.
    Ok,
    /// Comando aplicado, com dados (ex.: o break inserido).
    Data {
        /// Dados.
        data: serde_json::Value,
    },
    /// Comando recusado.
    Error {
        /// Código estável (ex.: `OUTPUT_NOT_FOUND`).
        code: String,
        /// Mensagem em português.
        message: String,
    },
}

/// Estado de uma saída.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    /// Desligada.
    Disabled,
    /// Aguardando (ex.: listener sem cliente).
    Idle,
    /// Conectando.
    Connecting,
    /// Conectada.
    Connected,
    /// Reconectando.
    Reconnecting,
    /// Enviando (UDP, HLS, SDI).
    Sending,
    /// Erro.
    Error,
}

/// Estatísticas SRT de uma entrada ou saída.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct SrtStats {
    /// Tempo de ida e volta.
    pub rtt_ms: f64,
    /// Banda estimada em kbit/s.
    pub bandwidth_kbps: f64,
    /// Perda no último segundo, em %.
    pub loss_pct: f64,
    /// Pacotes retransmitidos (acumulado).
    pub retransmitted: u64,
    /// Pacotes descartados (acumulado).
    pub dropped: u64,
    /// Quedas da conexão na última hora.
    #[serde(default)]
    pub drops_1h: u32,
}

/// Métricas de uma saída.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutputMetrics {
    /// Estado.
    pub state: OutputState,
    /// Bitrate medido.
    pub bitrate_kbps: f64,
    /// SRT, quando a saída é SRT.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srt: Option<SrtStats>,
    /// IP do caller conectado (saída SRT listener).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer: Option<String>,
}

/// Métricas do canal, enviadas 1 vez por segundo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    /// Entrada presente.
    pub input_present: bool,
    /// Formato detectado (ex.: "1080i59.94").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_format: Option<String>,
    /// Bitrate de entrada (entradas IP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_bitrate_kbps: Option<f64>,
    /// SRT da entrada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_srt: Option<SrtStats>,
    /// IP de quem está mandando o sinal (entrada SRT).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_peer: Option<String>,
    /// Erros de continuidade do TS de entrada (acumulado, TR 101 290 1.4).
    #[serde(default)]
    pub cc_errors: u64,
    /// Quadros por segundo processados.
    pub fps: f64,
    /// Quadros perdidos (acumulado).
    pub dropped_frames: u64,
    /// Closed caption presente.
    pub captions_present: bool,
    /// Pico de nível de cada faixa de áudio, em dBFS.
    #[serde(default)]
    pub audio_peak_dbfs: Vec<f64>,
    /// Métricas por saída (chave = id da saída).
    #[serde(default)]
    pub outputs: BTreeMap<String, OutputMetrics>,
    /// Codificador de vídeo em uso: `nvenc` (GPU), `x264` ou `x265` (processador).
    /// Ausente no decoder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_encoder: Option<String>,
    /// Legenda automática (Calíope), quando ligada no canal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_captions: Option<Box<AutoCaptionStats>>,
}

/// Estado da legenda automática no canal.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AutoCaptionStats {
    /// `iniciando`, `ouvindo`, `parada` ou `nao_instalada`.
    pub state: String,
    /// Modelo de reconhecimento.
    pub model: String,
    /// Atraso da última frase (fim da fala → texto pronto), em ms.
    pub latency_ms: u32,
    /// Tempo de processamento ÷ duração do áudio (acima de 1 = não acompanha).
    pub rtf: f32,
    /// Últimas linhas geradas (até 4).
    #[serde(default)]
    pub lines: Vec<String>,
    /// Áudio descartado para não atrasar (segundos, desde que o canal entrou).
    pub dropped_s: f32,
    /// Motivo, quando parada.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Eventos do worker para a API.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// Mudança de estado do canal.
    State {
        /// Novo estado.
        state: ChannelState,
        /// Motivo legível, quando houver.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Métricas periódicas.
    Metrics(Metrics),
    /// Nível de pico de cada faixa de áudio (dBFS), 5 vezes por segundo (US-2.2). Só
    /// alimenta os medidores do painel; não vai para o banco.
    AudioLevels {
        /// Pico por faixa.
        peaks: Vec<f64>,
    },
    /// Evento operacional (SCTE, formato, conexão SRT).
    Channel {
        /// Tipo (ex.: `scte35_out`, `input_format_changed`).
        kind: String,
        /// Dados.
        #[serde(default)]
        data: serde_json::Value,
    },
}

/// Mensagem do worker: resposta a comando ou evento espontâneo.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkerMessage {
    /// Resposta.
    Reply(Reply),
    /// Evento.
    Event(Event),
}

/// Erros de enquadramento e decodificação.
#[derive(Debug, thiserror::Error)]
pub enum FrameError {
    /// Linha acima de [`MAX_LINE_BYTES`].
    #[error("linha IPC com mais de {MAX_LINE_BYTES} bytes")]
    LineTooLong,
    /// JSON inválido.
    #[error("mensagem IPC inválida: {0}")]
    Invalid(#[from] serde_json::Error),
    /// Versão de protocolo diferente.
    #[error("versão de protocolo IPC {got} não suportada (esperada {IPC_PROTOCOL_VERSION})")]
    Version {
        /// Versão recebida.
        got: u16,
    },
}

/// Codifica uma mensagem como uma linha terminada em `\n`.
///
/// # Errors
/// Falha de serialização (não ocorre com os tipos deste crate).
pub fn encode_line<T: Serialize>(msg: &Envelope<T>) -> Result<Vec<u8>, FrameError> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    Ok(line)
}

/// Decodifica uma linha (sem o `\n`), conferindo a versão.
///
/// # Errors
/// JSON inválido ou versão diferente.
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<Envelope<T>, FrameError> {
    #[derive(Deserialize)]
    struct VersionOnly {
        v: u16,
    }
    let ver: VersionOnly = serde_json::from_slice(line)?;
    if ver.v != IPC_PROTOCOL_VERSION {
        return Err(FrameError::Version { got: ver.v });
    }
    Ok(serde_json::from_slice(line)?)
}

/// Acumula bytes lidos do socket e separa as linhas completas.
#[derive(Debug, Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
    discarding: bool,
}

impl LineBuffer {
    /// Acrescenta bytes e devolve as linhas completas (sem `\n`).
    ///
    /// Uma linha longa demais gera um [`FrameError::LineTooLong`] e é descartada
    /// até o próximo `\n`, sem derrubar a conexão.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Result<Vec<u8>, FrameError>> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == b'\n' {
                if self.discarding {
                    self.discarding = false;
                } else if !self.buf.is_empty() {
                    out.push(Ok(std::mem::take(&mut self.buf)));
                }
                continue;
            }
            if self.discarding {
                continue;
            }
            self.buf.push(b);
            if self.buf.len() > MAX_LINE_BYTES {
                self.buf.clear();
                self.discarding = true;
                out.push(Err(FrameError::LineTooLong));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comando_ping_tem_formato_estavel() {
        let line = encode_line(&Envelope::new(Some("c1".into()), Command::Ping)).unwrap();
        assert_eq!(line, b"{\"v\":1,\"id\":\"c1\",\"type\":\"ping\"}\n");
    }

    #[test]
    fn comando_splice_ida_e_volta() {
        let cmd = Command::Splice {
            direction: SpliceDirection::Out,
            duration_ms: Some(120_000),
            event_id: 42,
            preroll_ms: Some(4000),
            auto_return: None,
        };
        let line = encode_line(&Envelope::new(Some("c2".into()), cmd.clone())).unwrap();

        let back: Envelope<Command> = decode_line(&line[..line.len() - 1]).unwrap();

        assert_eq!(back.body, cmd);
        assert_eq!(back.id.as_deref(), Some("c2"));
    }

    #[test]
    fn worker_distingue_resposta_de_evento() {
        let reply: Envelope<WorkerMessage> =
            decode_line(br#"{"v":1,"id":"c1","type":"pong"}"#).unwrap();
        assert_eq!(reply.body, WorkerMessage::Reply(Reply::Pong));

        let ev: Envelope<WorkerMessage> =
            decode_line(br#"{"v":1,"type":"state","state":"no_input","reason":"SDI sem sinal"}"#)
                .unwrap();
        assert!(matches!(
            ev.body,
            WorkerMessage::Event(Event::State {
                state: ChannelState::NoInput,
                ..
            })
        ));
    }

    #[test]
    fn metricas_ida_e_volta() {
        let mut m = Metrics {
            input_present: true,
            input_format: Some("1080i59.94".into()),
            input_bitrate_kbps: None,
            input_srt: None,
            input_peer: None,
            cc_errors: 0,
            fps: 29.97,
            dropped_frames: 0,
            captions_present: true,
            audio_peak_dbfs: vec![-18.0, -20.5],
            outputs: BTreeMap::new(),
            video_encoder: Some("nvenc".into()),
            auto_captions: None,
        };
        m.outputs.insert(
            "o1".into(),
            OutputMetrics {
                state: OutputState::Connected,
                bitrate_kbps: 12_000.0,
                srt: Some(SrtStats {
                    rtt_ms: 4.0,
                    ..SrtStats::default()
                }),
                peer: None,
            },
        );
        let line = encode_line(&Envelope::new(
            None,
            WorkerMessage::Event(Event::Metrics(m)),
        ))
        .unwrap();

        let back: Envelope<WorkerMessage> = decode_line(&line[..line.len() - 1]).unwrap();

        let WorkerMessage::Event(Event::Metrics(m2)) = back.body else {
            panic!()
        };
        assert_eq!(m2.outputs["o1"].state, OutputState::Connected);
    }

    #[test]
    fn versao_diferente_e_recusada() {
        let err = decode_line::<Command>(br#"{"v":2,"type":"ping"}"#).unwrap_err();
        assert!(matches!(err, FrameError::Version { got: 2 }));
    }

    #[test]
    fn json_invalido_e_recusado() {
        assert!(matches!(
            decode_line::<Command>(b"{nao e json"),
            Err(FrameError::Invalid(_))
        ));
        assert!(matches!(
            decode_line::<Command>(br#"{"v":1,"type":"desconhecido"}"#),
            Err(FrameError::Invalid(_))
        ));
    }

    #[test]
    fn buffer_junta_linhas_partidas_e_separa_varias() {
        let mut lb = LineBuffer::default();

        assert!(lb.push(br#"{"v":1,"ty"#).is_empty());
        let lines = lb.push(b"pe\":\"ping\"}\n{\"v\":1,\"type\":\"shutdown\"}\n\n{\"v\"");

        assert_eq!(lines.len(), 2);
        let cmds: Vec<Command> = lines
            .into_iter()
            .map(|l| decode_line(&l.unwrap()).unwrap().body)
            .collect();
        assert_eq!(cmds, vec![Command::Ping, Command::Shutdown]);
    }

    #[test]
    fn linha_longa_demais_e_descartada_e_o_buffer_se_recupera() {
        let mut lb = LineBuffer::default();
        let big = vec![b'x'; MAX_LINE_BYTES + 10];

        let r = lb.push(&big);
        assert_eq!(r.len(), 1);
        assert!(matches!(r[0], Err(FrameError::LineTooLong)));

        let r = lb.push(b"resto da linha longa\n{\"v\":1,\"type\":\"ping\"}\n");
        assert_eq!(r.len(), 1);
        assert_eq!(
            decode_line::<Command>(r[0].as_ref().unwrap()).unwrap().body,
            Command::Ping
        );
    }
}
