//! Whether the process is up, and whether the stores every route needs answered recently.
//! One background probe does the checking, so a request here never reaches a store.
use crate::keys::Keys;
use h4_adapters::{Directory, LiveStore};
use h4_auth::Identity;
use h4_core::{Product, ProviderKey};
use std::{
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use tokio_postgres::Config;

const INTERVAL: Duration = Duration::from_secs(1);
/// Several intervals, so one slow probe does not flap the answer.
const FRESH: Duration = Duration::from_secs(7);

#[derive(Clone, Default)]
pub struct Readiness(Arc<Mutex<Option<Instant>>>);

impl Readiness {
    /// Unknown is not ready.
    pub fn ready(&self) -> bool {
        self.0
            .lock()
            .is_ok_and(|last| last.is_some_and(|at| at.elapsed() < FRESH))
    }
    fn set(&self, at: Option<Instant>) {
        if let Ok(mut last) = self.0.lock() {
            *last = at;
        }
    }
}

/// Probes the authorization database and Redis until the process ends.
pub fn start(database: Config, redis_url: String, keys: Keys) -> Result<Readiness, &'static str> {
    let key = ProviderKey::new(Product::Bhive, "h4-readiness").map_err(|_| "invalid probe key")?;
    let readiness = Readiness::default();
    let report = readiness.clone();
    thread::spawn(move || {
        let mut directory = Directory::new(database);
        let mut store = None;
        loop {
            let started = Instant::now();
            // Everything an update needs besides Redis: signing keys, the membership lookup for each
            // product, and the visibility check searches use. No one has the nil identity.
            let nobody = Identity {
                user_id: Default::default(),
                session_id: Default::default(),
            };
            let authorization_ok = keys.available()
                && [Product::Bhive, Product::Recon]
                    .iter()
                    .all(|product| directory.memberships(*product, nobody).is_ok())
                && directory.visible(&key).is_ok();
            if store.is_none() {
                store = LiveStore::connect(&redis_url, 60).ok();
            }
            // Only while updates can be authorized, so any such outage makes search warm up.
            let redis_ok =
                authorization_ok && store.as_mut().is_some_and(|s| s.keep_alive().is_ok());
            report.set(redis_ok.then_some(started));
            thread::sleep(INTERVAL);
        }
    });
    Ok(readiness)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_only_after_a_recent_success() {
        let readiness = Readiness::default();
        assert!(!readiness.ready());
        readiness.set(Some(Instant::now()));
        assert!(readiness.ready());
        readiness.set(Instant::now().checked_sub(FRESH));
        assert!(!readiness.ready());
        readiness.set(None);
        assert!(!readiness.ready());
    }
}
