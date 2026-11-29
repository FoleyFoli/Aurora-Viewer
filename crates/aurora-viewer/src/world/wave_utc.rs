//! Monotonic extrapolation of the main circuit's epoch samples. Some grids send region uptime instead.
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug)]
pub struct WaveUtc {
    base: Instant,
    epoch: f64,
    correction: f64,
    last_precise: Option<f64>,
}

fn wall() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

impl Default for WaveUtc {
    fn default() -> Self {
        Self::at(Instant::now(), wall())
    }
}

impl WaveUtc {
    fn at(base: Instant, epoch: f64) -> Self {
        Self {
            base,
            epoch,
            correction: 0.0,
            last_precise: None,
        }
    }

    pub fn login(&mut self, server_second: f64, received: Instant) {
        let now = Instant::now();
        let local = wall() - now.saturating_duration_since(received).as_secs_f64();
        // Whole-second login responses are a coarse source. Keep subsecond UTC
        // on correctly timed machines; otherwise start at the middle of the reported second.
        let epoch = if (946_684_800.0..7_258_118_400.0).contains(&server_second) && (server_second + 0.5 - local).abs() > 1.5 {
            server_second + 0.5
        } else {
            local
        };
        *self = Self::at(received, epoch);
    }

    pub fn simulator(&mut self, micros: u64, received: Instant) {
        let epoch = micros as f64 / 1_000_000.0;
        let predicted = self.unix(received);
        if received < self.base || (epoch - predicted).abs() > 300.0 || self.last_precise.is_some_and(|last| epoch <= last) {
            return;
        }
        // The first microsecond sample supersedes the coarse login anchor.
        // Subsequent one-way network jitter is slewed at no more than 5%.
        let first = self.last_precise.is_none();
        self.base = received;
        self.epoch = if first { epoch } else { predicted };
        self.correction = if first { 0.0 } else { epoch - predicted };
        self.last_precise = Some(epoch);
        if first {
            log::info!("Water wave clock anchored to main simulator UTC");
        }
    }

    pub fn unix(&self, at: Instant) -> f64 {
        let dt = if at >= self.base {
            at.duration_since(self.base).as_secs_f64()
        } else {
            -self.base.duration_since(at).as_secs_f64()
        };
        let limit = dt.max(0.0) * 0.05;
        self.epoch + dt + self.correction.clamp(-limit, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn wave_utc_rejects_uptime_and_delayed_packets_and_slews_jitter() {
        let t = Instant::now();
        let epoch = 1_795_644_000.0;
        let mut a = WaveUtc::at(t, epoch);
        let later = |s| t + Duration::from_secs(s);
        a.simulator(87_000_000, later(1));
        assert_eq!(a.unix(later(2)), epoch + 2.0);
        a.simulator(((epoch + 2.125) * 1e6) as u64, later(2));
        assert_eq!(a.unix(later(3)), epoch + 3.125);
        a.simulator(((epoch + 2.0) * 1e6) as u64, later(3));
        assert_eq!(a.unix(later(4)), epoch + 4.125);
        a.simulator(((epoch + 3.925) * 1e6) as u64, later(4));
        assert_eq!(a.unix(later(4)), epoch + 4.125);
        assert!((a.unix(later(5)) - (epoch + 5.075)).abs() < 1e-6);
    }
}
