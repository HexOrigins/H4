//! Deletes a stored position as soon as its provider stops being authorized.
//! Reads recheck authorization separately, and positions expire, so a delayed removal is bounded.
use h4_adapters::{Directory, LiveStore};
use std::{sync::mpsc, thread, time::Duration};
use tokio_postgres::Config;

pub fn start(database: Config, redis_url: String) -> Result<(), &'static str> {
    let (ready, listening) = mpsc::channel();
    thread::spawn(move || {
        let mut listener = Directory::new(database);
        let mut store = None;
        loop {
            let ready = ready.clone();
            let failed = listener.watch(
                move || {
                    let _ = ready.send(());
                },
                |key| {
                    if store.is_none() {
                        store = LiveStore::connect(&redis_url, 60).ok();
                    }
                    let removed = store.as_mut().is_some_and(|s| s.withdraw(key).is_ok());
                    if !removed {
                        store = None;
                        eprintln!("revocation: position removal failed; retrying");
                    }
                    removed
                },
            );
            if failed.is_err() {
                eprintln!("revocation: listener disconnected; retrying");
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
    listening
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "revocation listener unavailable")
}
