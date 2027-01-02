use h4_core::ProviderKey;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

/// Update budgets are per provider, so one provider never uses up another's.
#[derive(Default)]
pub struct Limits {
    searches: Option<Instant>,
    failures: Option<Instant>,
    providers: HashMap<ProviderKey, Instant>,
    users: HashMap<u128, Instant>,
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
        take(&mut self.searches, Instant::now(), 1, 10)
    }
    /// Checked before any database work, so one signed-in account cannot keep the server busy. Allows
    /// more than a provider's budget because one person may report for both products.
    pub fn user(&mut self, id: u128) -> bool {
        let now = Instant::now();
        self.users.retain(|_, deadline| *deadline > now);
        let mut next = self.users.get(&id).copied();
        if !take(&mut next, now, 1, 10) {
            return false;
        }
        if let Some(deadline) = next {
            self.users.insert(id, deadline);
        }
        true
    }
    pub fn update(&mut self, key: &ProviderKey) -> bool {
        let now = Instant::now();
        self.providers.retain(|_, deadline| *deadline > now);
        let mut next = self.providers.get(key).copied();
        if !take(&mut next, now, 1, 5) {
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

#[test]
fn one_provider_does_not_use_up_another() {
    let mut limits = Limits::default();
    let key = |n: u32| {
        ProviderKey::new(h4_core::Product::Bhive, format!("provider-{n}")).expect("valid key")
    };
    for _ in 0..5 {
        assert!(limits.update(&key(0)));
    }
    assert!(!limits.update(&key(0)));
    assert!((1..500).all(|n| limits.update(&key(n))));
}

#[test]
fn one_user_is_limited_without_limiting_others() {
    let mut limits = Limits::default();
    for _ in 0..10 {
        assert!(limits.user(1));
    }
    assert!(!limits.user(1));
    assert!(limits.user(2));
}
