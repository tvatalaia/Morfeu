//! Formato de exposição de texto do Prometheus (versão 0.0.4), para o `/metrics`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Uma família de métricas (mesmo nome, vários rótulos).
#[derive(Debug, Default)]
struct Family {
    help: String,
    kind: &'static str,
    samples: Vec<(Vec<(String, String)>, f64)>,
}

/// Monta o texto, agrupando as amostras por nome.
#[derive(Debug, Default)]
pub struct Exposition {
    families: BTreeMap<String, Family>,
}

impl Exposition {
    /// Medida instantânea.
    pub fn gauge(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: f64) {
        self.add(name, help, "gauge", labels, value);
    }

    /// Contador (só cresce).
    pub fn counter(&mut self, name: &str, help: &str, labels: &[(&str, &str)], value: f64) {
        self.add(name, help, "counter", labels, value);
    }

    fn add(
        &mut self,
        name: &str,
        help: &str,
        kind: &'static str,
        labels: &[(&str, &str)],
        value: f64,
    ) {
        let f = self
            .families
            .entry(name.to_string())
            .or_insert_with(|| Family {
                help: help.to_string(),
                kind,
                samples: Vec::new(),
            });
        f.samples.push((
            labels
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
            value,
        ));
    }

    /// Texto final.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::new();
        for (name, f) in &self.families {
            let _ = writeln!(out, "# HELP {name} {}", escape_help(&f.help));
            let _ = writeln!(out, "# TYPE {name} {}", f.kind);
            for (labels, v) in &f.samples {
                out.push_str(name);
                if !labels.is_empty() {
                    out.push('{');
                    let parts: Vec<String> = labels
                        .iter()
                        .map(|(k, v)| format!("{k}=\"{}\"", escape_label(v)))
                        .collect();
                    out.push_str(&parts.join(","));
                    out.push('}');
                }
                let _ = writeln!(out, " {}", number(*v));
            }
        }
        out
    }
}

fn number(v: f64) -> String {
    if v.is_nan() {
        "NaN".into()
    } else if v.is_infinite() {
        if v > 0.0 { "+Inf" } else { "-Inf" }.into()
    } else {
        format!("{v}")
    }
}

fn escape_help(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n")
}

fn escape_label(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agrupa_e_escapa() {
        let mut e = Exposition::default();
        e.gauge(
            "morfeu_channel_up",
            "Canal no ar",
            &[("channel", "Externa \"1\"")],
            1.0,
        );
        e.gauge("morfeu_cpu_percent", "Uso de CPU", &[], 12.5);
        e.gauge(
            "morfeu_channel_up",
            "Canal no ar",
            &[("channel", "Programa")],
            0.0,
        );
        e.counter("morfeu_frames_total", "Quadros", &[], f64::NAN);
        let t = e.render();
        assert_eq!(
            t,
            "# HELP morfeu_channel_up Canal no ar\n# TYPE morfeu_channel_up gauge\n\
             morfeu_channel_up{channel=\"Externa \\\"1\\\"\"} 1\n\
             morfeu_channel_up{channel=\"Programa\"} 0\n\
             # HELP morfeu_cpu_percent Uso de CPU\n# TYPE morfeu_cpu_percent gauge\n\
             morfeu_cpu_percent 12.5\n\
             # HELP morfeu_frames_total Quadros\n# TYPE morfeu_frames_total counter\n\
             morfeu_frames_total NaN\n"
        );
    }
}
