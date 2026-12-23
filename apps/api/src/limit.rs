//! Limits how much data one address or one game can send, so that a key taken
//! out of a game cannot fill the disk.

use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use dashmap::DashMap;

const MINUTE: Duration = Duration::from_secs(60);

/// One allowance per key. It holds up to a minute's worth and refills steadily.
#[derive(Debug)]
pub struct Limiter<K: Eq + Hash> {
    per_minute: f64,
    left: DashMap<K, (f64, Instant)>,
    swept: Mutex<Instant>,
}

impl<K: Eq + Hash> Limiter<K> {
    /// `per_minute` = 0 turns the limit off.
    pub fn new(per_minute: u32) -> Self {
        Self {
            per_minute: per_minute.into(),
            left: DashMap::new(),
            swept: Mutex::new(Instant::now()),
        }
    }

    /// Takes `cost` from the allowance of `key`, or returns how many seconds to
    /// wait until it fits.
    pub fn take(&self, key: K, cost: f64, now: Instant) -> Result<(), u64> {
        if self.per_minute == 0.0 {
            return Ok(());
        }
        self.sweep(now);
        let cost = cost.min(self.per_minute);
        let mut entry = self.left.entry(key).or_insert((self.per_minute, now));
        let (left, seen) = *entry;
        let refill = now.saturating_duration_since(seen).as_secs_f64() / 60.0 * self.per_minute;
        let left = (left + refill).min(self.per_minute);
        if left >= cost {
            *entry = (left - cost, now);
            return Ok(());
        }
        *entry = (left, now);
        Err(((cost - left) / self.per_minute * 60.0).ceil() as u64)
    }

    /// An allowance is full again after a minute, the same as one never used.
    fn sweep(&self, now: Instant) {
        let Ok(mut swept) = self.swept.try_lock() else {
            return;
        };
        if now.saturating_duration_since(*swept) >= MINUTE {
            *swept = now;
            self.left
                .retain(|_, (_, seen)| now.saturating_duration_since(*seen) < MINUTE);
        }
    }
}

/// One home or phone owns a whole IPv6 /64, so it counts as one address.
pub fn network(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => {
            let [a, b, c, d, ..] = v6.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_minute_of_allowance_then_wait_then_refill() {
        let limiter = Limiter::new(60);
        let start = Instant::now();
        assert_eq!(limiter.take("a", 60.0, start), Ok(()));
        assert_eq!(limiter.take("a", 10.0, start), Err(10));
        assert_eq!(
            limiter.take("b", 10.0, start),
            Ok(()),
            "others are not affected"
        );
        let later = start + Duration::from_secs(10);
        assert_eq!(limiter.take("a", 10.0, later), Ok(()));
        assert_eq!(limiter.take("a", 1.0, later), Err(1));
    }

    #[test]
    fn a_request_larger_than_the_limit_passes_when_the_allowance_is_full() {
        let limiter = Limiter::new(10);
        let start = Instant::now();
        assert_eq!(limiter.take(1, 500.0, start), Ok(()));
        assert!(limiter.take(1, 500.0, start).is_err());
        assert_eq!(limiter.take(1, 500.0, start + MINUTE), Ok(()));
    }

    #[test]
    fn zero_turns_it_off() {
        let limiter = Limiter::new(0);
        for _ in 0..100 {
            assert_eq!(limiter.take(1, 1e9, Instant::now()), Ok(()));
        }
    }

    #[test]
    fn idle_entries_are_forgotten() {
        let limiter = Limiter::new(10);
        let start = Instant::now();
        for i in 0..1000 {
            limiter.take(i, 1.0, start).unwrap();
        }
        limiter.take(0, 1.0, start + MINUTE).unwrap();
        assert_eq!(limiter.left.len(), 1);
    }

    #[test]
    fn addresses_are_grouped_by_network() {
        let ip = |s: &str| network(s.parse().unwrap());
        assert_eq!(ip("2001:db8:1:2:aaaa::1"), ip("2001:db8:1:2:bbbb::9"));
        assert_ne!(ip("2001:db8:1:2::1"), ip("2001:db8:1:3::1"));
        assert_eq!(ip("::ffff:203.0.113.7"), ip("203.0.113.7"));
        assert_ne!(ip("203.0.113.7"), ip("203.0.113.8"));
    }
}
