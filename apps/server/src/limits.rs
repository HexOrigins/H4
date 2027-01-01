use h4_core::ProviderKey;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

// This local listener shares one source budget across all loopback connections.
#[derive(Default)]
pub struct Limits {
    source: Option<Instant>,
    failures: Option<Instant>,
    providers: HashMap<ProviderKey, Instant>,
}

fn take(next: &mut Option<Instant>, now: Instant, interval: u64, burst: u32) -> bool {
    let step = Duration::from_secs(interval);
    let start = next.unwrap_or(now).max(now);
    if start > now + step * (burst - 1) {
        return false;
    }
    *next = Some(start + step);
    true
}

impl Limits {
    pub fn failed(&mut self) -> bool {
        take(&mut self.failures, Instant::now(), 2, 3)
    }
    /// A product backend's searches: ten at once, then one a second.
    pub fn search(&mut self) -> bool {
        take(&mut self.source, Instant::now(), 1, 10)
    }
    pub fn update(&mut self, key: &ProviderKey) -> bool {
        let now = Instant::now();
        self.providers.retain(|_, deadline| *deadline > now);
        let mut next = self.providers.get(key).copied();
        if !take(&mut next, now, 1, 5) || !take(&mut self.source, now, 1, 5) {
            return false;
        }
        if let Some(deadline) = next {
            self.providers.insert(key.clone(), deadline);
        }
        true
    }
}

#[test]
fn burst_and_refill() {
    let mut next = None;
    let now = Instant::now();
    for _ in 0..5 {
        assert!(take(&mut next, now, 1, 5));
    }
    assert!(!take(&mut next, now, 1, 5));
    assert!(take(&mut next, now + Duration::from_secs(1), 1, 5));
}
