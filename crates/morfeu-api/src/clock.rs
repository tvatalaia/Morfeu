//! Relógio injetável: produção usa o relógio do sistema; testes avançam o tempo à mão.

use std::sync::Mutex;
use std::time::Duration;

use time::format_description::FormatItem;
use time::macros::format_description;
use time::OffsetDateTime;

/// Fonte de hora atual (UTC).
pub trait Clock: Send + Sync + std::fmt::Debug {
    /// Agora.
    fn now(&self) -> OffsetDateTime;
}

/// Relógio do sistema.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

/// Relógio de teste.
#[derive(Debug)]
pub struct TestClock(Mutex<OffsetDateTime>);

impl TestClock {
    /// Começa em 2026-12-06 12:00:00 UTC.
    #[must_use]
    pub fn new() -> Self {
        Self(Mutex::new(time::macros::datetime!(2026-12-06 12:00:00 UTC)))
    }

    /// Avança o relógio.
    pub fn advance(&self, d: Duration) {
        let mut t = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *t += d;
    }
}

impl Default for TestClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for TestClock {
    fn now(&self) -> OffsetDateTime {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

const ISO: &[FormatItem<'static>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z");

/// Formata em ISO-8601 UTC com milissegundos. O formato fixo permite comparar
/// as datas como texto no `SQLite` (`DATABASE_SCHEMA.md` §1).
#[must_use]
pub fn iso(t: OffsetDateTime) -> String {
    t.to_offset(time::UtcOffset::UTC)
        .format(ISO)
        .unwrap_or_default()
}

/// Lê uma data gravada por [`iso`].
#[must_use]
pub fn parse_iso(s: &str) -> Option<OffsetDateTime> {
    time::PrimitiveDateTime::parse(s, ISO)
        .ok()
        .map(time::PrimitiveDateTime::assume_utc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formato_iso_ida_e_volta_e_ordenavel() {
        let c = TestClock::new();
        let a = iso(c.now());
        c.advance(Duration::from_millis(1500));
        let b = iso(c.now());

        assert_eq!(a, "2026-12-06T12:00:00.000Z");
        assert_eq!(b, "2026-12-06T12:00:01.500Z");
        assert!(a < b);
        assert_eq!(parse_iso(&b), Some(c.now()));
    }
}
