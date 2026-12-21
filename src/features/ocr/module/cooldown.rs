use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Cooldown {
    until: Option<Instant>,
    attempts: u32,
}

impl Cooldown {
    fn reject(&mut self, now: Instant, header: Option<u64>) {
        let fallback = 60u64 << self.attempts.min(4);
        self.attempts = self.attempts.saturating_add(1);
        let seconds = header.filter(|s| *s > 0).unwrap_or(fallback);
        let deadline = now + Duration::from_secs(seconds.min(u32::MAX as u64));
        self.until = Some(self.until.map_or(deadline, |old| old.max(deadline)));
    }

    fn remaining(&self, now: Instant) -> Option<u64> {
        let wait = self.until?.checked_duration_since(now)?;
        (!wait.is_zero()).then(|| wait.as_secs() + u64::from(wait.subsec_nanos() != 0))
    }
}

static LIMIT: Mutex<Cooldown> = Mutex::new(Cooldown {
    until: None,
    attempts: 0,
});

pub(super) fn remaining() -> Option<u64> {
    LIMIT.lock().ok()?.remaining(Instant::now())
}

pub(super) fn success() {
    if let Ok(mut state) = LIMIT.lock() {
        *state = Cooldown::default();
    }
}

fn parse_delay(value: &str, now: i64) -> Option<u64> {
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
        u64::try_from(date.timestamp().saturating_sub(now)).ok()
    })
}

pub(super) fn reject(header: &str) {
    let delay = parse_delay(header, chrono::Utc::now().timestamp());
    if let Ok(mut state) = LIMIT.lock() {
        state.reject(Instant::now(), delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respects_seconds_and_http_date() {
        assert_eq!(parse_delay(" 90 ", 0), Some(90));
        assert_eq!(parse_delay("Thu, 01 Jan 1970 00:02:00 GMT", 10), Some(110));
        assert_eq!(parse_delay("invalid", 0), None);
    }
    #[test]
    fn backoff_never_retries_early() {
        let start = Instant::now();
        let mut state = Cooldown::default();
        state.reject(start, None);
        assert_eq!(
            state.remaining(start + Duration::from_millis(59999)),
            Some(1)
        );
        let later = start + Duration::from_secs(60);
        assert_eq!(state.remaining(later), None);
        state.reject(later, None);
        assert_eq!(state.remaining(later), Some(120));
        state.reject(later, Some(600));
        assert_eq!(state.remaining(later), Some(600));
    }
}
