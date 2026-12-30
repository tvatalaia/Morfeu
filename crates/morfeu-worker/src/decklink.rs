//! Detecção das placas DeckLink pelo GStreamer (`morfeu-worker decklink`).
//!
//! Usa o provedor de dispositivos do plugin `decklink` (o mesmo que o
//! `gst-device-monitor-1.0` mostra). Cada dispositivo aparece como fonte (`Video/Source`,
//! entrada SDI: Mini Recorder) e/ou destino (`Video/Sink`, saída SDI: Mini Monitor). A
//! API grava o resultado na tabela `sdi_port` (T5.14/T7.x).

use gst::prelude::*;
use gstreamer as gst;
use serde::Serialize;

/// Uma porta DeckLink encontrada.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Port {
    /// `device-number` do GStreamer.
    pub device: i32,
    /// Nome da placa (ex.: "DeckLink Mini Recorder").
    pub model: String,
    /// Recebe vídeo (entrada SDI).
    pub input: bool,
    /// Gera vídeo (saída SDI).
    pub output: bool,
}

/// Resultado da detecção.
#[derive(Debug, Clone, Serialize)]
pub struct Probe {
    /// O plugin `decklink` do GStreamer está instalado.
    pub plugin: bool,
    /// Portas encontradas (vazio sem placa ou sem o driver Desktop Video).
    pub ports: Vec<Port>,
}

/// Junta os dispositivos (um por direção) numa porta por `device-number`.
#[must_use]
pub fn merge(found: &[(i32, String, bool)]) -> Vec<Port> {
    let mut ports: Vec<Port> = Vec::new();
    for (device, name, is_src) in found {
        let p = if let Some(p) = ports.iter_mut().find(|p| p.device == *device) {
            p
        } else {
            ports.push(Port {
                device: *device,
                model: name.clone(),
                input: false,
                output: false,
            });
            ports.last_mut().unwrap_or_else(|| unreachable!())
        };
        if *is_src {
            p.input = true;
        } else {
            p.output = true;
        }
    }
    ports.sort_by_key(|p| p.device);
    ports
}

/// Procura as placas.
///
/// # Errors
/// O GStreamer não iniciou.
pub fn probe() -> Result<Probe, String> {
    gst::init().map_err(|e| e.to_string())?;
    let plugin = gst::ElementFactory::find("decklinkvideosrc").is_some()
        || gst::ElementFactory::find("decklinkvideosink").is_some();
    if !plugin {
        return Ok(Probe {
            plugin,
            ports: Vec::new(),
        });
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Video/Source"), None);
    monitor.add_filter(Some("Video/Sink"), None);
    monitor
        .start()
        .map_err(|e| format!("monitor de dispositivos: {e}"))?;
    let mut found = Vec::new();
    for d in monitor.devices() {
        let Some(props) = d.properties() else {
            continue;
        };
        // só o provedor da DeckLink tem `device-number` (o resto: câmeras, v4l2…)
        let Ok(device) = props.get::<i32>("device-number") else {
            continue;
        };
        let class = d.device_class();
        let is_src = class.contains("Source");
        found.push((device, d.display_name().to_string(), is_src));
    }
    monitor.stop();
    Ok(Probe {
        plugin,
        ports: merge(&found),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorder_e_monitor_viram_entrada_e_saida() {
        let ports = merge(&[
            (1, "DeckLink Mini Monitor".into(), false),
            (0, "DeckLink Mini Recorder".into(), true),
            (2, "DeckLink Duo".into(), true),
            (2, "DeckLink Duo".into(), false),
        ]);
        assert_eq!(
            ports,
            vec![
                Port {
                    device: 0,
                    model: "DeckLink Mini Recorder".into(),
                    input: true,
                    output: false
                },
                Port {
                    device: 1,
                    model: "DeckLink Mini Monitor".into(),
                    input: false,
                    output: true
                },
                Port {
                    device: 2,
                    model: "DeckLink Duo".into(),
                    input: true,
                    output: true
                },
            ]
        );
    }
}
