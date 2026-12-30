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
    /// `persistent-id` do GStreamer (não muda se a ordem das placas mudar).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistent_id: Option<i64>,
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
pub fn merge(found: &[(i32, String, bool, Option<i64>)]) -> Vec<Port> {
    let mut ports: Vec<Port> = Vec::new();
    for (device, name, is_src, pid) in found {
        let p = if let Some(p) = ports.iter_mut().find(|p| p.device == *device) {
            p
        } else {
            ports.push(Port {
                device: *device,
                model: name.clone(),
                input: false,
                output: false,
                persistent_id: None,
            });
            ports.last_mut().unwrap_or_else(|| unreachable!())
        };
        if p.persistent_id.is_none() {
            p.persistent_id = *pid;
        }
        if *is_src {
            p.input = true;
        } else {
            p.output = true;
        }
    }
    ports.sort_by_key(|p| p.device);
    ports
}

/// `device-number` de um dispositivo DeckLink: nas propriedades (o GStreamer 1.28 do
/// servidor manda como `guint`; versões antigas, `gint`) ou, se não vierem, no elemento
/// que o dispositivo cria. `None` para o que não é DeckLink (câmeras USB, v4l2…).
fn device_number(d: &gst::Device) -> Option<i32> {
    if let Some(p) = d.properties() {
        if let Ok(n) = p.get::<u32>("device-number") {
            return i32::try_from(n).ok();
        }
        if let Ok(n) = p.get::<i32>("device-number") {
            return Some(n);
        }
    }
    let e = d.create_element(None).ok()?;
    let factory = e.factory()?;
    if !factory.name().starts_with("decklink") {
        return None;
    }
    e.find_property("device-number")?;
    Some(e.property::<i32>("device-number"))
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
        if let Some(device) = device_number(&d) {
            let is_src = d.device_class().contains("Source");
            let pid = d
                .properties()
                .and_then(|p| p.get::<i64>("persistent-id").ok())
                .filter(|v| *v >= 0);
            // "DeckLink Mini Recorder", sem o "(Video Capture)" do nome de exibição
            let model = d
                .properties()
                .and_then(|p| p.get::<String>("model-name").ok())
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| d.display_name().to_string());
            found.push((device, model, is_src, pid));
        }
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
            (0, "DeckLink Mini Monitor".into(), false, None),
            (
                1,
                "DeckLink Mini Recorder".into(),
                true,
                Some(2_595_873_822),
            ),
            (2, "DeckLink Duo".into(), true, None),
            (2, "DeckLink Duo".into(), false, Some(7)),
        ]);
        let p = |device, model: &str, input, output, persistent_id| Port {
            device,
            model: model.into(),
            input,
            output,
            persistent_id,
        };
        assert_eq!(
            ports,
            vec![
                p(0, "DeckLink Mini Monitor", false, true, None),
                p(
                    1,
                    "DeckLink Mini Recorder",
                    true,
                    false,
                    Some(2_595_873_822)
                ),
                p(2, "DeckLink Duo", true, true, Some(7)),
            ]
        );
    }
}
