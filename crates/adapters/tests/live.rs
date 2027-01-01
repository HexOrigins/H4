use h4_adapters::{Error, LiveStore, Outcome};
use h4_core::{Product, ProviderKey};
use h4_geo::{Point, Rejection};
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant, SystemTime},
};

struct Redis {
    dir: PathBuf,
    child: Option<Child>,
}

impl Redis {
    fn new() -> Self {
        let dir = std::env::current_dir()
            .unwrap()
            .join("../../target")
            .canonicalize()
            .unwrap()
            .join(format!(
                "r{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .unwrap()
                    .subsec_nanos()
            ));
        fs::create_dir(&dir).unwrap();
        let mut redis = Self { dir, child: None };
        redis.start();
        redis
    }

    fn url(&self) -> String {
        format!("unix://{}", self.dir.join("r.sock").display())
    }

    fn start(&mut self) {
        self.child = Some(
            Command::new("redis-server")
                .current_dir(&self.dir)
                .args([
                    "--port",
                    "0",
                    "--save",
                    "",
                    "--appendonly",
                    "no",
                    "--unixsocket",
                ])
                .arg(self.dir.join("r.sock"))
                .args(["--unixsocketperm", "700"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start redis-server from PATH"),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.dir.join("r.sock").exists() {
            assert!(
                self.child.as_mut().unwrap().try_wait().unwrap().is_none(),
                "redis-server exited during startup"
            );
            assert!(
                Instant::now() < deadline,
                "redis-server socket did not appear"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        let _ = fs::remove_file(self.dir.join("r.sock"));
    }
}

impl Drop for Redis {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore = "requires redis-server"]
fn concurrent_writers_and_restart_reject_replay() {
    restart(false);
    restart(true);
}

fn restart(snapshot: bool) {
    let mut redis = Redis::new();
    let url = redis.url();
    let mut store = LiveStore::connect(&url, 60).unwrap();
    let point = Point::new(40.7, -74.0).unwrap();
    let key = ProviderKey::new(Product::Bhive, "recovery-provider").unwrap();
    let other = ProviderKey::new(Product::Recon, "recovery-provider").unwrap();
    thread::sleep(Duration::from_millis(30));
    let older = SystemTime::now();
    thread::sleep(Duration::from_millis(30));
    let newer = SystemTime::now();

    let barrier = Arc::new(Barrier::new(4));
    let writers: Vec<_> = [(older, 1), (newer, 2), (newer, 2)]
        .into_iter()
        .map(|(time, capacity)| {
            let url = url.clone();
            let key = key.clone();
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                let writer = LiveStore::connect(&url, 60);
                barrier.wait();
                writer
                    .unwrap()
                    .heartbeat(&key, point, time, 5.0, capacity)
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let outcomes: Vec<_> = writers
        .into_iter()
        .map(|writer| writer.join().unwrap())
        .collect();
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, Outcome::Accepted))
            .count(),
        if matches!(outcomes[0], Outcome::Accepted) {
            2
        } else {
            1
        }
    );
    let found = store
        .nearby(Product::Bhive, point, 1.0, |_| Ok(true))
        .unwrap();
    assert_eq!(found.providers.len(), 1);
    assert_eq!(found.providers[0].key, key);
    assert!(
        store
            .nearby(key.product(), point, 1., |candidate| Ok(candidate != &key))
            .unwrap()
            .providers
            .is_empty()
    );
    assert!(matches!(
        store.nearby(key.product(), point, 1., |_| Err(Error::Unavailable)),
        Err(Error::Unavailable)
    ));
    assert_eq!(found.providers[0].capacity, 2);
    assert!(matches!(
        store.heartbeat(&key, point, older, 5.0, 1).unwrap(),
        Outcome::NotNewer
    ));
    assert!(matches!(
        store.heartbeat(&other, point, newer, 5.0, 3).unwrap(),
        Outcome::Accepted
    ));

    if snapshot {
        redis::cmd("SAVE")
            .query::<()>(
                &mut redis::Client::open(url.as_str())
                    .unwrap()
                    .get_connection()
                    .unwrap(),
            )
            .unwrap();
    }
    redis.stop();
    assert!(
        store
            .nearby(Product::Bhive, point, 1.0, |_| Ok(true))
            .is_err()
    );
    assert!(
        store
            .heartbeat(&key, point, SystemTime::now(), 5.0, 4)
            .is_err()
    );
    thread::sleep(Duration::from_millis(30));
    redis.start();
    let mut recovered = LiveStore::connect(&url, 60).unwrap();
    let after_restart = SystemTime::now();
    for replay_key in [&key, &other] {
        assert!(matches!(
            recovered
                .heartbeat(replay_key, point, newer, 5.0, 2)
                .unwrap(),
            Outcome::Expired
        ));
    }
    assert!(
        recovered
            .nearby(Product::Bhive, point, 1.0, |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    assert!(
        recovered
            .nearby(Product::Recon, point, 1.0, |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    thread::sleep(Duration::from_millis(30));
    let fresh = SystemTime::now().max(after_restart);
    assert!(matches!(
        recovered.heartbeat(&key, point, fresh, 5.0, 7).unwrap(),
        Outcome::Accepted
    ));
    let found = recovered
        .nearby(Product::Bhive, point, 1.0, |_| Ok(true))
        .unwrap();
    assert_eq!(found.providers.len(), 1);
    assert_eq!(found.providers[0].key, key);
    assert_eq!(found.providers[0].capacity, 7);
}
#[test]
fn refuses_missing_endpoint() {
    assert!(LiveStore::connect("", 1).is_err());
}

#[test]
#[ignore = "requires isolated Redis fixture"]
fn availability() {
    let redis = Redis::new();
    let url = redis.url();
    assert!(url.starts_with("unix:///"));
    let mut store = LiveStore::connect(&url, 1).unwrap();
    let a = Product::Bhive;
    let b = Product::Recon;
    let key = ProviderKey::new(a, "same").unwrap();
    let other = ProviderKey::new(b, "same").unwrap();
    let p = Point::new(0., 179.9999).unwrap();
    let q = Point::new(0., -179.9999).unwrap();
    let now = SystemTime::now();
    assert_eq!(
        store.heartbeat(&key, p, now, 101., 1),
        Err(Error::Rejected(Rejection::PoorAccuracy))
    );
    assert_eq!(
        store.heartbeat(&key, p, now - Duration::from_secs(61), 1., 1),
        Err(Error::Rejected(Rejection::Stale))
    );
    assert_eq!(
        store.heartbeat(&key, p, now + Duration::from_secs(10), 1., 1),
        Err(Error::Rejected(Rejection::Future))
    );
    assert_eq!(
        store.heartbeat(&key, p, now - Duration::from_secs(2), 1., 1),
        Ok(Outcome::Expired)
    );
    assert_eq!(store.heartbeat(&key, p, now, 1., 2), Ok(Outcome::Accepted));
    assert_eq!(store.heartbeat(&key, q, now, 1., 0), Ok(Outcome::NotNewer));
    assert!(
        store
            .nearby(b, q, 1., |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    assert!(
        store
            .nearby(a, q, 0.02, |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    let found = store.nearby(a, q, 0.023, |_| Ok(true)).unwrap();
    assert_eq!(found.providers[0].key, key);
    assert_eq!(found.providers[0].capacity, 2);
    assert_eq!(
        store.heartbeat(&other, q, now, 1., 1),
        Ok(Outcome::Accepted)
    );
    assert_eq!(
        store.heartbeat(&key, p, now + Duration::from_micros(1), 1., 0),
        Ok(Outcome::Accepted)
    );
    assert!(
        store
            .nearby(a, q, 1., |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    assert_eq!(
        store
            .nearby(b, q, 1., |_| Ok(true))
            .unwrap()
            .providers
            .len(),
        1
    );
    let mut inspect = redis::Client::open(url.as_str())
        .unwrap()
        .get_connection()
        .unwrap();
    let fields: Vec<String> = redis::cmd("HKEYS")
        .arg("h4:v2:{BHIVE}:p:same")
        .query(&mut inspect)
        .unwrap();
    assert_eq!(fields, ["obs"]);
    std::thread::sleep(Duration::from_millis(1100));
    assert!(
        store
            .nearby(b, q, 1., |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
    assert_eq!(store.cleanup(a, 10).unwrap(), 0);
    let mut conn = redis::Client::open(url.as_str())
        .unwrap()
        .get_connection()
        .unwrap();
    for product in [a, b] {
        let keys: Vec<String> = redis::cmd("KEYS")
            .arg(format!("h4:v2:{{{product}}}:*"))
            .query(&mut conn)
            .unwrap();
        assert_eq!(keys, vec![format!("h4:v2:{{{product}}}:epoch")]);
    }
}

#[test]
#[ignore = "requires redis-server"]
fn bounded_search_and_corrupt_rows() {
    let redis = Redis::new();
    let url = redis.url();
    let mut store = LiveStore::connect(&url, 60).unwrap();
    let mut conn = redis::Client::open(url.as_str())
        .unwrap()
        .get_connection()
        .unwrap();
    let p = Point::new(26., -80.).unwrap();
    let product = Product::Bhive;
    for i in 0..502 {
        let key = ProviderKey::new(product, format!("id{i:04}")).unwrap();
        assert_eq!(
            store.heartbeat(&key, p, SystemTime::now(), 1., 1),
            Ok(Outcome::Accepted)
        );
    }
    redis::cmd("HSET")
        .arg("h4:v2:{BHIVE}:p:id0000")
        .arg("lat")
        .arg("nan")
        .query::<i32>(&mut conn)
        .unwrap();
    let result = store.nearby(product, p, 1., |_| Ok(true)).unwrap();
    assert_eq!(result.corrupt_rows, 1);
    assert!(result.truncated);
    assert_eq!(result.providers.len(), 500);
    assert_eq!(result.providers[0].key.provider_id(), "id0001");
    redis::cmd("EVAL")
        .arg("for i=1,1500 do redis.call('ZADD',KEYS[1],9999999999999,'ghost'..i) end return 1")
        .arg(1)
        .arg("h4:v2:{BHIVE}:exp")
        .query::<i32>(&mut conn)
        .unwrap();
    assert!(matches!(
        store.nearby(product, p, 1., |_| Ok(true)),
        Err(Error::TooManyCandidates)
    ));
    assert!(matches!(
        LiveStore::connect(&url, 1),
        Err(Error::InvalidTtl)
    ));
}

#[test]
#[ignore = "requires redis-server"]
fn impossible_jump_does_not_replace_last_fix() {
    let redis = Redis::new();
    let mut store = LiveStore::connect(&redis.url(), 60).unwrap();
    let key = ProviderKey::new(Product::Bhive, "jump").unwrap();
    let origin = Point::new(0.0, 179.9999).unwrap();
    let across = Point::new(0.0, -179.9999).unwrap();
    let far = Point::new(1.0, 0.0).unwrap();
    let first = SystemTime::now();
    assert_eq!(
        store.heartbeat(&key, origin, first, 20.0, 1),
        Ok(Outcome::Accepted)
    );
    thread::sleep(Duration::from_millis(30));
    let second = SystemTime::now();
    assert_eq!(
        store.heartbeat(&key, across, second, 20.0, 2),
        Ok(Outcome::Accepted)
    );
    thread::sleep(Duration::from_millis(30));
    let third = SystemTime::now();
    assert_eq!(
        store.heartbeat(&key, far, third, 1.0, 3),
        Err(Error::Implausible)
    );
    assert_eq!(
        store.heartbeat(&key, far, second, 1.0, 3),
        Ok(Outcome::NotNewer)
    );
    assert_eq!(
        store
            .nearby(Product::Bhive, across, 0.1, |_| Ok(true))
            .unwrap()
            .providers[0]
            .capacity,
        2
    );
    assert_eq!(
        store.heartbeat(&key, far, third, 1.0, 0),
        Ok(Outcome::Accepted)
    );
    assert!(
        store
            .nearby(Product::Bhive, across, 1.0, |_| Ok(true))
            .unwrap()
            .providers
            .is_empty()
    );
}

#[test]
#[ignore = "requires redis-server"]
fn withdraw_removes_the_position_and_blocks_in_flight_observations() {
    let redis = Redis::new();
    let mut store = LiveStore::connect(&redis.url(), 60).unwrap();
    let key = ProviderKey::new(Product::Bhive, "revoked").unwrap();
    let other = ProviderKey::new(Product::Recon, "revoked").unwrap();
    let point = Point::new(26.1224, -80.1373).unwrap();
    thread::sleep(Duration::from_millis(5));
    let in_flight = SystemTime::now();
    for k in [&key, &other] {
        assert_eq!(
            store.heartbeat(k, point, in_flight, 5.0, 1),
            Ok(Outcome::Accepted)
        );
    }
    let later = SystemTime::now();
    thread::sleep(Duration::from_millis(5));
    store.withdraw(&key).unwrap();
    let count = |store: &mut LiveStore, product| {
        store
            .nearby(product, point, 1.0, |_| Ok(true))
            .unwrap()
            .providers
            .len()
    };
    assert_eq!(count(&mut store, Product::Bhive), 0);
    assert_eq!(count(&mut store, Product::Recon), 1);
    assert_eq!(
        store.heartbeat(&key, point, later, 5.0, 1),
        Ok(Outcome::NotNewer)
    );
    thread::sleep(Duration::from_millis(5));
    assert_eq!(
        store.heartbeat(&key, point, SystemTime::now(), 5.0, 1),
        Ok(Outcome::Accepted)
    );
}

#[test]
#[ignore = "needs redis-server"]
fn five_hundred_candidates_are_authorized_in_one_call() {
    let redis = Redis::new();
    let mut store = LiveStore::connect(&redis.url(), 60).unwrap();
    let point = Point::new(26.1, -80.1).unwrap();
    for n in 0..500 {
        let key = ProviderKey::new(Product::Bhive, format!("bee-{n}")).unwrap();
        store
            .heartbeat(&key, point, SystemTime::now(), 5.0, 1)
            .unwrap();
    }
    let mut calls = 0;
    let found = store
        .nearby_batch(Product::Bhive, point, 1.0, |keys| {
            calls += 1;
            Ok(keys
                .iter()
                .map(|key| key.provider_id() != "bee-7")
                .collect())
        })
        .unwrap();
    assert_eq!((calls, found.providers.len()), (1, 499));
    assert!(
        found
            .providers
            .iter()
            .all(|p| p.key.provider_id() != "bee-7")
    );
    assert!(matches!(
        store.nearby_batch(Product::Bhive, point, 1.0, |_| Ok(Vec::new())),
        Err(Error::Unavailable)
    ));
}
