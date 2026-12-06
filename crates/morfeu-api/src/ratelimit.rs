//! Limite de requisições por janela fixa de 1 minuto (`API_SPEC.md` §7).

use std::collections::HashMap;
use std::sync::Mutex;

/// Limitador em memória (um servidor só; ARCHITECTURE §4.3).
#[derive(Debug, Default)]
pub struct RateLimiter {
    windows: Mutex<HashMap<String, (i64, u32)>>,
}

impl RateLimiter {
    /// Conta uma requisição de `key` no instante `now_s` (segundos Unix).
    ///
    /// # Errors
    /// Segundos até a próxima janela, quando o limite estourou.
    pub fn hit(&self, key: &str, limit: u32, now_s: i64) -> Result<(), u64> {
        let minute = now_s.div_euclid(60);
        let mut w = self
            .windows
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if w.len() > 10_000 {
            w.retain(|_, (m, _)| *m == minute);
        }
        let entry = w.entry(key.to_string()).or_insert((minute, 0));
        if entry.0 != minute {
            *entry = (minute, 0);
        }
        if entry.1 >= limit {
            let retry = 60 - now_s.rem_euclid(60);
            return Err(u64::try_from(retry).unwrap_or(60));
        }
        entry.1 += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estoura_no_limite_e_libera_no_minuto_seguinte() {
        let l = RateLimiter::default();
        let t = 1_800_000_010; // 10 s dentro do minuto
        for _ in 0..3 {
            l.hit("a", 3, t).unwrap();
        }
        assert_eq!(l.hit("a", 3, t + 5), Err(45));
        assert!(l.hit("b", 3, t).is_ok(), "chaves independentes");
        assert!(l.hit("a", 3, t + 50).is_ok(), "novo minuto");
    }
}
