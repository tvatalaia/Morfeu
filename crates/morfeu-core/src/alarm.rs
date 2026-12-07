//! Motor de alarmes (US-9.2): persistência para abrir, histerese para fechar e
//! agregação de alarmes "piscando" em `ALARME_INTERMITENTE`.
//!
//! Puro e determinístico: recebe sinais (condição ligada/desligada ou um valor medido)
//! com o instante em milissegundos e devolve as transições em [`Tracker::tick`]. A API
//! grava as transições, publica no WebSocket e enfileira as notificações.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Código do alarme que agrega os "piscando".
pub const INTERMITTENT: &str = "ALARME_INTERMITENTE";

/// Severidade, da mais grave para a mais branda.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Crítico.
    Critical,
    /// Maior.
    Major,
    /// Menor.
    Minor,
    /// Aviso.
    Warning,
    /// Informativo.
    Info,
}

impl Severity {
    /// Nome no banco e na API.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "critical",
            Self::Major => "major",
            Self::Minor => "minor",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }

    /// `true` quando é tão grave quanto `min` ou mais.
    #[must_use]
    pub fn at_least(self, min: Self) -> bool {
        self <= min
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Severity {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s {
            "critical" => Self::Critical,
            "major" => Self::Major,
            "minor" => Self::Minor,
            "warning" => Self::Warning,
            "info" => Self::Info,
            _ => return Err(format!("severidade desconhecida: {s}")),
        })
    }
}

/// Definição de um tipo de alarme (tabela `alarm_definition`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Definition {
    /// Código.
    pub code: String,
    /// Severidade.
    pub severity: Severity,
    /// Limite do valor medido (alarmes por valor); no `ALARME_INTERMITENTE`, o número de
    /// aberturas na janela.
    pub threshold: Option<f64>,
    /// Tempo que a condição precisa durar para abrir; no `ALARME_INTERMITENTE`, a janela.
    pub persistence_ms: u64,
    /// Tempo que a condição precisa ficar normal para fechar (histerese).
    pub clear_persistence_ms: u64,
    /// Ligado.
    pub enabled: bool,
}

impl Definition {
    /// Definição usada para um código sem cadastro: maior, sem atrasos.
    #[must_use]
    pub fn fallback(code: &str) -> Self {
        Self {
            code: code.to_string(),
            severity: Severity::Major,
            threshold: None,
            persistence_ms: 0,
            clear_persistence_ms: 0,
            enabled: true,
        }
    }
}

/// Objeto alarmado: tipo, canal (ou sistema) e saída.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub struct Key {
    /// Código.
    pub code: String,
    /// Canal; `None` = sistema.
    pub channel_id: Option<String>,
    /// Saída.
    pub output_id: Option<String>,
}

impl Key {
    /// Atalho.
    #[must_use]
    pub fn new(code: &str, channel_id: Option<&str>, output_id: Option<&str>) -> Self {
        Self {
            code: code.to_string(),
            channel_id: channel_id.map(str::to_string),
            output_id: output_id.map(str::to_string),
        }
    }

    fn object(&self) -> (Option<String>, Option<String>) {
        (self.channel_id.clone(), self.output_id.clone())
    }
}

/// Mudança de estado de um alarme.
#[derive(Debug, Clone, PartialEq)]
pub enum Transition {
    /// Abriu.
    Open {
        /// Objeto.
        key: Key,
        /// Severidade no momento da abertura.
        severity: Severity,
        /// Valor que disparou.
        value: Option<f64>,
        /// Mensagem.
        message: String,
        /// Notifica (falso enquanto o objeto está intermitente).
        notify: bool,
    },
    /// Fechou.
    Clear {
        /// Objeto.
        key: Key,
        /// Severidade com que abriu.
        severity: Severity,
        /// Notifica.
        notify: bool,
    },
}

impl Transition {
    /// Objeto da transição.
    #[must_use]
    pub const fn key(&self) -> &Key {
        match self {
            Self::Open { key, .. } | Self::Clear { key, .. } => key,
        }
    }
}

#[derive(Debug)]
struct Obj {
    condition: bool,
    /// Instante da última mudança da condição.
    changed_ms: u64,
    open: Option<Severity>,
    value: Option<f64>,
    message: String,
    /// Aberturas recentes (para detectar o "pisca").
    opens: VecDeque<u64>,
    /// Fechamento suspenso até este instante (alarmes restaurados após reinício da API).
    grace_until: u64,
}

#[derive(Debug, Default)]
struct Flapping {
    codes: BTreeSet<String>,
    last_open_ms: u64,
    open: Option<Severity>,
}

/// O motor.
#[derive(Debug, Default)]
pub struct Tracker {
    defs: BTreeMap<String, Definition>,
    objs: BTreeMap<Key, Obj>,
    flapping: BTreeMap<(Option<String>, Option<String>), Flapping>,
}

impl Tracker {
    /// Motor com as definições.
    #[must_use]
    pub fn new(defs: impl IntoIterator<Item = Definition>) -> Self {
        let mut t = Self::default();
        t.set_definitions(defs);
        t
    }

    /// Troca as definições (o usuário alterou limites ou severidades).
    pub fn set_definitions(&mut self, defs: impl IntoIterator<Item = Definition>) {
        self.defs = defs.into_iter().map(|d| (d.code.clone(), d)).collect();
    }

    /// Definição em uso para um código.
    #[must_use]
    pub fn definition(&self, code: &str) -> Definition {
        self.defs
            .get(code)
            .cloned()
            .unwrap_or_else(|| Definition::fallback(code))
    }

    /// Condição ligada ou desligada (alarmes de estado: entrada perdida, SRT caído…).
    pub fn signal(
        &mut self,
        key: &Key,
        active: bool,
        value: Option<f64>,
        message: &str,
        now_ms: u64,
    ) {
        let o = self.objs.entry(key.clone()).or_insert_with(|| Obj {
            condition: false,
            changed_ms: now_ms,
            open: None,
            value: None,
            message: String::new(),
            opens: VecDeque::new(),
            grace_until: 0,
        });
        if active {
            o.value = value.or(o.value);
            if !message.is_empty() {
                o.message = message.to_string();
            }
        }
        if o.condition != active {
            o.condition = active;
            o.changed_ms = now_ms;
        }
    }

    /// Valor medido, comparado com o limite da definição (alarmes por limite: CPU, disco,
    /// temperatura). Sem limite cadastrado, não alarma.
    pub fn observe(&mut self, key: &Key, value: f64, message: &str, now_ms: u64) {
        let active = self
            .definition(&key.code)
            .threshold
            .is_some_and(|t| value >= t);
        self.signal(key, active, Some(value), message, now_ms);
        if let Some(o) = self.objs.get_mut(key) {
            o.value = Some(value);
        }
    }

    /// Alarme que já estava aberto antes de a API reiniciar: segue aberto e só fecha se a
    /// condição não for confirmada até `grace_until`.
    pub fn restore(&mut self, key: &Key, severity: Severity, now_ms: u64, grace_until: u64) {
        self.objs.insert(
            key.clone(),
            Obj {
                condition: false,
                changed_ms: now_ms,
                open: Some(severity),
                value: None,
                message: String::new(),
                opens: VecDeque::new(),
                grace_until,
            },
        );
        if key.code == INTERMITTENT {
            let f = self.flapping.entry(key.object()).or_default();
            f.open = Some(severity);
            f.last_open_ms = now_ms;
        }
    }

    /// Todas as condições de um canal voltam ao normal (canal parado ou excluído).
    pub fn reset_channel(&mut self, channel_id: &str, now_ms: u64) {
        for (k, o) in &mut self.objs {
            if k.channel_id.as_deref() == Some(channel_id) && o.condition {
                o.condition = false;
                o.changed_ms = now_ms;
            }
        }
        for ((ch, _), f) in &mut self.flapping {
            if ch.as_deref() == Some(channel_id) {
                // fecha no próximo tick, sem esperar a janela
                f.last_open_ms = 0;
                f.codes.clear();
            }
        }
    }

    /// Alarmes abertos agora.
    #[must_use]
    pub fn open_keys(&self) -> Vec<Key> {
        self.objs
            .iter()
            .filter(|(_, o)| o.open.is_some())
            .map(|(k, _)| k.clone())
            .collect()
    }

    /// Avalia persistência e histerese e devolve o que abriu e fechou.
    pub fn tick(&mut self, now_ms: u64) -> Vec<Transition> {
        let mut out = Vec::new();
        let flap = self.definition(INTERMITTENT);
        let flap_window = flap.persistence_ms.max(1);
        // limite entre 2 e 1000 aberturas: a conversão não perde nada
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let flap_opens = flap.threshold.map_or(5, |t| t.clamp(2.0, 1000.0) as usize);
        let keys: Vec<Key> = self
            .objs
            .keys()
            .filter(|k| k.code != INTERMITTENT)
            .cloned()
            .collect();
        for key in keys {
            let def = self.definition(&key.code);
            let object = key.object();
            let flapping_now = self
                .flapping
                .get(&object)
                .is_some_and(|f| f.open.is_some() && f.codes.contains(&key.code));
            let Some(o) = self.objs.get_mut(&key) else {
                continue;
            };
            let elapsed = now_ms.saturating_sub(o.changed_ms);
            match (o.open, o.condition && def.enabled) {
                (None, true) if elapsed >= def.persistence_ms => {
                    o.open = Some(def.severity);
                    o.opens.push_back(now_ms);
                    while o
                        .opens
                        .front()
                        .is_some_and(|t| now_ms.saturating_sub(*t) > flap_window)
                    {
                        o.opens.pop_front();
                    }
                    let opens = o.opens.len();
                    out.push(Transition::Open {
                        key: key.clone(),
                        severity: def.severity,
                        value: o.value,
                        message: o.message.clone(),
                        notify: !flapping_now,
                    });
                    if flap.enabled && opens >= flap_opens {
                        let f = self.flapping.entry(object).or_default();
                        f.codes.insert(key.code.clone());
                        f.last_open_ms = now_ms;
                    } else if let Some(f) = self.flapping.get_mut(&object) {
                        if f.codes.contains(&key.code) {
                            f.last_open_ms = now_ms;
                        }
                    }
                }
                (Some(sev), false)
                    if (elapsed >= def.clear_persistence_ms || !def.enabled)
                        && now_ms >= o.grace_until =>
                {
                    o.open = None;
                    o.value = None;
                    out.push(Transition::Clear {
                        key,
                        severity: sev,
                        notify: !flapping_now,
                    });
                }
                _ => {}
            }
        }
        self.tick_flapping(now_ms, &flap, &mut out);
        // descarta objetos normais e sem histórico recente
        self.objs.retain(|_, o| {
            o.open.is_some()
                || o.condition
                || o.opens
                    .back()
                    .is_some_and(|t| now_ms.saturating_sub(*t) <= flap_window)
        });
        out
    }

    fn tick_flapping(&mut self, now_ms: u64, flap: &Definition, out: &mut Vec<Transition>) {
        for ((ch, oid), f) in &mut self.flapping {
            let key = Key {
                code: INTERMITTENT.to_string(),
                channel_id: ch.clone(),
                output_id: oid.clone(),
            };
            match f.open {
                None if !f.codes.is_empty() => {
                    f.open = Some(flap.severity);
                    let codes: Vec<&str> = f.codes.iter().map(String::as_str).collect();
                    out.push(Transition::Open {
                        key,
                        severity: flap.severity,
                        value: None,
                        message: format!(
                            "Alarme abrindo e fechando seguidamente: {}",
                            codes.join(", ")
                        ),
                        notify: true,
                    });
                }
                Some(sev) if now_ms.saturating_sub(f.last_open_ms) >= flap.clear_persistence_ms => {
                    f.open = None;
                    f.codes.clear();
                    out.push(Transition::Clear {
                        key,
                        severity: sev,
                        notify: true,
                    });
                }
                _ => {}
            }
        }
        self.flapping
            .retain(|_, f| f.open.is_some() || !f.codes.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn def(code: &str, sev: Severity, persist: u64, clear: u64) -> Definition {
        Definition {
            code: code.into(),
            severity: sev,
            threshold: None,
            persistence_ms: persist,
            clear_persistence_ms: clear,
            enabled: true,
        }
    }

    fn flap_def() -> Definition {
        Definition {
            threshold: Some(3.0),
            ..def(INTERMITTENT, Severity::Warning, 60_000, 30_000)
        }
    }

    fn k(code: &str) -> Key {
        Key::new(code, Some("ch1"), None)
    }

    fn opened(t: &[Transition]) -> Vec<(&str, bool)> {
        t.iter()
            .filter_map(|t| match t {
                Transition::Open { key, notify, .. } => Some((key.code.as_str(), *notify)),
                Transition::Clear { .. } => None,
            })
            .collect()
    }

    fn cleared(t: &[Transition]) -> Vec<(&str, bool)> {
        t.iter()
            .filter_map(|t| match t {
                Transition::Clear { key, notify, .. } => Some((key.code.as_str(), *notify)),
                Transition::Open { .. } => None,
            })
            .collect()
    }

    #[test]
    fn abre_so_depois_da_persistencia() {
        let mut t = Tracker::new([def("ENTRADA_PERDIDA", Severity::Critical, 1000, 0)]);
        t.signal(&k("ENTRADA_PERDIDA"), true, None, "sem sinal", 0);
        assert!(t.tick(999).is_empty());
        let tr = t.tick(1000);
        assert_eq!(opened(&tr), [("ENTRADA_PERDIDA", true)]);
        let Transition::Open {
            severity, message, ..
        } = &tr[0]
        else {
            unreachable!()
        };
        assert_eq!(*severity, Severity::Critical);
        assert_eq!(message, "sem sinal");
        assert!(t.tick(5000).is_empty(), "abre uma vez só");
    }

    #[test]
    fn condicao_curta_nao_abre() {
        let mut t = Tracker::new([def("ENTRADA_PERDIDA", Severity::Critical, 1000, 0)]);
        t.signal(&k("ENTRADA_PERDIDA"), true, None, "", 0);
        t.tick(500);
        t.signal(&k("ENTRADA_PERDIDA"), false, None, "", 600);
        assert!(t.tick(2000).is_empty());
        assert!(t.open_keys().is_empty());
    }

    #[test]
    fn histerese_segura_o_fechamento() {
        let mut t = Tracker::new([def("SRT_DESCONECTADO", Severity::Major, 0, 5000)]);
        let key = k("SRT_DESCONECTADO");
        t.signal(&key, true, None, "", 0);
        assert_eq!(opened(&t.tick(0)).len(), 1);
        t.signal(&key, false, None, "", 1000);
        assert!(t.tick(3000).is_empty());
        // voltou antes da histerese: segue aberto, sem nova notificação
        t.signal(&key, true, None, "", 4000);
        assert!(t.tick(9000).is_empty());
        t.signal(&key, false, None, "", 10_000);
        assert!(t.tick(14_999).is_empty());
        assert_eq!(cleared(&t.tick(15_000)), [("SRT_DESCONECTADO", true)]);
    }

    #[test]
    fn limite_por_valor() {
        let mut t = Tracker::new([Definition {
            threshold: Some(90.0),
            ..def("CPU_ALTA", Severity::Warning, 2000, 1000)
        }]);
        let key = Key::new("CPU_ALTA", None, None);
        t.observe(&key, 50.0, "", 0);
        t.observe(&key, 95.0, "CPU em 95%", 1000);
        assert!(t.tick(2500).is_empty());
        t.observe(&key, 97.0, "CPU em 97%", 3000);
        let tr = t.tick(3000);
        let Transition::Open { value, message, .. } = &tr[0] else {
            panic!("{tr:?}")
        };
        assert_eq!(*value, Some(97.0));
        assert_eq!(message, "CPU em 97%");
        t.observe(&key, 40.0, "", 4000);
        assert_eq!(cleared(&t.tick(5000)), [("CPU_ALTA", true)]);
    }

    #[test]
    fn pisca_vira_intermitente_e_para_de_notificar() {
        let mut t = Tracker::new([def("ENTRADA_INSTAVEL", Severity::Major, 0, 0), flap_def()]);
        let key = k("ENTRADA_INSTAVEL");
        let mut notified = 0;
        let mut flap_opened = 0;
        for i in 0..10u64 {
            t.signal(&key, true, None, "", i * 2000);
            let tr = t.tick(i * 2000);
            notified += opened(&tr)
                .iter()
                .filter(|(c, n)| *c == "ENTRADA_INSTAVEL" && *n)
                .count();
            flap_opened += opened(&tr)
                .iter()
                .filter(|(c, _)| *c == INTERMITTENT)
                .count();
            t.signal(&key, false, None, "", i * 2000 + 1000);
            let tr = t.tick(i * 2000 + 1000);
            notified += cleared(&tr).iter().filter(|(_, n)| *n).count();
        }
        // 3 aberturas notificadas (a 3ª dispara o intermitente) e 2 fechamentos
        assert_eq!(notified, 5);
        assert_eq!(flap_opened, 1);
        // estabiliza: o intermitente fecha depois da janela de calma
        let tr = t.tick(20_000 + 30_000);
        assert_eq!(cleared(&tr), [(INTERMITTENT, true)]);
    }

    #[test]
    fn intermitente_traz_os_codigos_na_mensagem() {
        let mut t = Tracker::new([def("X", Severity::Minor, 0, 0), flap_def()]);
        let mut msgs = Vec::new();
        for i in 0..3u64 {
            t.signal(&k("X"), true, None, "", i * 10);
            for tr in t.tick(i * 10) {
                if let Transition::Open { key, message, .. } = tr {
                    if key.code == INTERMITTENT {
                        msgs.push(message);
                    }
                }
            }
            t.signal(&k("X"), false, None, "", i * 10 + 5);
            t.tick(i * 10 + 5);
        }
        assert_eq!(msgs.len(), 1);
        assert!(msgs[0].contains('X'), "{msgs:?}");
    }

    #[test]
    fn definicao_desligada_fecha_e_nao_abre() {
        let mut t = Tracker::new([def("CC_AUSENTE", Severity::Major, 0, 0)]);
        t.signal(&k("CC_AUSENTE"), true, None, "", 0);
        assert_eq!(opened(&t.tick(0)).len(), 1);
        t.set_definitions([Definition {
            enabled: false,
            ..def("CC_AUSENTE", Severity::Major, 0, 0)
        }]);
        assert_eq!(cleared(&t.tick(10)).len(), 1);
        assert!(t.tick(20).is_empty());
    }

    #[test]
    fn restaurado_fecha_so_depois_da_carencia() {
        let mut t = Tracker::new([def("SRT_DESCONECTADO", Severity::Major, 0, 0)]);
        let key = k("SRT_DESCONECTADO");
        t.restore(&key, Severity::Major, 0, 20_000);
        assert!(t.tick(10_000).is_empty());
        // o worker confirma: segue aberto sem nova notificação
        t.signal(&key, true, None, "", 12_000);
        assert!(t.tick(25_000).is_empty());
        t.signal(&key, false, None, "", 26_000);
        assert_eq!(cleared(&t.tick(26_000)).len(), 1);
        // outro restaurado e não confirmado fecha ao fim da carência
        let k2 = Key::new("SRT_DESCONECTADO", Some("ch2"), None);
        t.restore(&k2, Severity::Major, 30_000, 50_000);
        assert!(t.tick(49_999).is_empty());
        assert_eq!(cleared(&t.tick(50_000)).len(), 1);
    }

    #[test]
    fn parar_o_canal_fecha_os_alarmes_dele() {
        let mut t = Tracker::new([def("A", Severity::Major, 0, 10_000)]);
        t.signal(&k("A"), true, None, "", 0);
        t.signal(&Key::new("A", Some("ch2"), None), true, None, "", 0);
        assert_eq!(t.tick(0).len(), 2);
        t.reset_channel("ch1", 100);
        let tr = t.tick(10_100);
        assert_eq!(tr.len(), 1);
        assert_eq!(tr[0].key().channel_id.as_deref(), Some("ch1"));
    }

    #[test]
    fn severidade_ordena_e_filtra() {
        assert!(Severity::Critical.at_least(Severity::Major));
        assert!(Severity::Major.at_least(Severity::Major));
        assert!(!Severity::Minor.at_least(Severity::Major));
        assert_eq!("warning".parse::<Severity>().unwrap(), Severity::Warning);
        assert!("x".parse::<Severity>().is_err());
    }
}
