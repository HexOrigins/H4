//! Real `LiveStore::nearby` output from a disposable redis-server, then ranked.
use h4_adapters::{LiveStore, Outcome};
use h4_core::{Product, ProviderKey};
use h4_geo::Point;
use h4_matching::{Candidate, Eligibility, ExclusionReason, Rejection, Snapshot, rank};
use std::{
    fs,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
};

struct Redis {
    dir: PathBuf,
    child: Child,
}

impl Redis {
    fn start() -> Self {
        let dir = std::env::current_dir()
            .unwrap()
            .join("../../target")
            .canonicalize()
            .unwrap()
            .join(format!("m{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let child = Command::new("redis-server")
            .current_dir(&dir)
            .args(["--port", "0", "--save", "", "--appendonly", "no"])
            .args(["--unixsocket", "r.sock", "--unixsocketperm", "700"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start redis-server from PATH");
        let mut redis = Self { dir, child };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !redis.dir.join("r.sock").exists() {
            assert!(
                redis.child.try_wait().unwrap().is_none() && Instant::now() < deadline,
                "redis-server did not start"
            );
            thread::sleep(Duration::from_millis(10));
        }
        redis
    }

    fn url(&self) -> String {
        format!("unix://{}", self.dir.join("r.sock").display())
    }
}

impl Drop for Redis {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
#[ignore = "requires redis-server"]
fn ranks_real_nearby_results_for_one_product() {
    let redis = Redis::start();
    let mut store = LiveStore::connect(&redis.url(), 60).unwrap();
    // End the search warm-up without waiting for it.
    assert!(
        Command::new("redis-cli")
            .arg("-s")
            .arg(redis.url().trim_start_matches("unix://"))
            .args(["HSET", "h4:v2:{BHIVE}:epoch", "warm", "0"])
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
    let origin = Point::new(26.1224, -80.1373).unwrap();
    thread::sleep(Duration::from_millis(30));
    let mut beat = |product, id: &str, lat_offset: f64, capacity| {
        let key = ProviderKey::new(product, id).unwrap();
        let point = Point::new(26.1224 + lat_offset, -80.1373).unwrap();
        assert_eq!(
            store.heartbeat(&key, point, SystemTime::now(), 5.0, capacity),
            Ok(Outcome::Accepted)
        );
    };
    beat(Product::Bhive, "far", 0.02, 3);
    beat(Product::Bhive, "tie-b", 0.01, 1);
    beat(Product::Bhive, "tie-a", 0.01, 1);
    beat(Product::Bhive, "unqualified", 0.001, 1);
    beat(Product::Bhive, "undecided", 0.002, 1);
    beat(Product::Bhive, "busy", 0.003, 0);
    beat(Product::Recon, "other-product", 0.0, 1);

    let searched_at = SystemTime::now();
    let found = store
        .nearby(Product::Bhive, origin, 5.0, |_| Ok(true))
        .unwrap();
    let snapshot = || Snapshot {
        searched_at,
        truncated: found.truncated,
        candidates: found
            .providers
            .iter()
            .map(|p| Candidate {
                key: p.key.clone(),
                free_capacity: p.capacity,
                straight_line_km: p.distance_km,
                // Stands in for the product's qualification check.
                eligibility: match p.key.provider_id() {
                    "unqualified" => Eligibility::Ineligible,
                    "undecided" => Eligibility::Unknown,
                    _ => Eligibility::Eligible,
                },
            })
            .collect(),
    };

    let result = rank(Product::Bhive, snapshot(), SystemTime::now()).unwrap();
    let ids: Vec<_> = result.ranked.iter().map(ProviderKey::provider_id).collect();
    // "busy" has no free capacity, so the live store never returns it.
    assert_eq!(ids, ["tie-a", "tie-b", "far"]);
    let excluded: Vec<_> = result
        .excluded
        .iter()
        .map(|e| (e.key.provider_id(), e.reason))
        .collect();
    assert_eq!(
        excluded,
        [
            ("undecided", ExclusionReason::EligibilityUnknown),
            ("unqualified", ExclusionReason::Ineligible),
        ]
    );
    assert_eq!(
        rank(Product::Recon, snapshot(), SystemTime::now()),
        Err(Rejection::ProductMismatch)
    );
}
