//! "Who is nearby?" for a product backend. Every failure is an error, never an empty list.
use crate::limits::Limits;
use h4_adapters::{Coverage, Directory, Error, LiveStore};
use h4_contracts::{
    DEFAULT_NEARBY_LIMIT, MAX_NEARBY_LIMIT, MAX_NEARBY_RADIUS_M, MAX_PRODUCT_KEY_BYTES,
    MIN_PRODUCT_KEY_BYTES, NearbyError, NearbyRequest, NearbyResponse, parse_object,
};
use h4_core::Product;
use h4_geo::Point;
use h4_matching::{Candidate, Eligibility, Snapshot, rank};
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant, SystemTime};
use subtle::ConstantTimeEq;

/// Latest point in a search at which the visibility answer still counts.
const AUTHORIZATION_DEADLINE: Duration = Duration::from_secs(3);

/// The answer counts only if it arrived by the deadline, so a slow last check fails the search too.
fn by<T>(deadline: Instant, check: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    if Instant::now() >= deadline {
        return Err(Error::Unavailable);
    }
    let answer = check()?;
    if Instant::now() >= deadline {
        return Err(Error::Unavailable);
    }
    Ok(answer)
}

/// The SHA-256 of a product's backend key. The key itself is never held.
#[derive(Clone, Copy)]
pub struct KeyHash([u8; 32]);

impl KeyHash {
    /// 64 hexadecimal characters.
    pub fn from_hex(hex: &str) -> Option<Self> {
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut hash = [0; 32];
        for (byte, pair) in hash.iter_mut().zip(hex.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Self(hash))
    }
    /// Compares digests in constant time.
    pub fn admits(&self, key: &str) -> bool {
        let right_length = (MIN_PRODUCT_KEY_BYTES..=MAX_PRODUCT_KEY_BYTES).contains(&key.len());
        bool::from(Sha256::digest(key)[..].ct_eq(&self.0)) && right_length
    }
    pub fn same(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

/// One product's search connections, so a search never waits on the other product or on ingestion.
pub struct Search {
    pub product: Product,
    pub coverage: Coverage,
    pub directory: Directory,
    pub store: LiveStore,
}

impl Search {
    pub fn find(&mut self, body: &[u8], request_id: String) -> Result<NearbyResponse, NearbyError> {
        let input: NearbyRequest = parse_object(body).ok_or(NearbyError::InvalidRequest)?;
        let limit = input.limit.unwrap_or(DEFAULT_NEARBY_LIMIT);
        let point = Point::new(input.lat, input.lng).map_err(|_| NearbyError::InvalidRequest)?;
        if !(input.radius_m > 0.0 && input.radius_m <= MAX_NEARBY_RADIUS_M)
            || !(1..=MAX_NEARBY_LIMIT).contains(&limit)
        {
            return Err(NearbyError::InvalidRequest);
        }
        let markets = self
            .coverage
            .markets_covering(point)
            .map_err(|_| NearbyError::Unavailable)?;
        if markets.is_empty() {
            return Ok(NearbyResponse::OutsideCoverage { request_id });
        }
        let searched_at = SystemTime::now();
        let deadline = Instant::now() + AUTHORIZATION_DEADLINE;
        let (directory, product) = (&mut self.directory, self.product);
        let found = self
            .store
            .nearby_batch(self.product, point, input.radius_m / 1000.0, |keys| {
                by(deadline, || {
                    directory
                        .visible_batch(product, keys)
                        .map_err(|_| Error::Unavailable)
                })
            })
            .map_err(|error| match error {
                Error::UnsupportedLatitude => NearbyError::InvalidRequest,
                _ => NearbyError::Unavailable,
            })?;
        // A row that cannot be read may be a provider who should have been listed.
        if found.corrupt_rows > 0 {
            return Err(NearbyError::Unavailable);
        }
        let snapshot = Snapshot {
            searched_at,
            truncated: found.truncated,
            candidates: found
                .providers
                .into_iter()
                .map(|provider| Candidate {
                    key: provider.key,
                    free_capacity: provider.capacity,
                    straight_line_km: provider.distance_km,
                    // Qualifications are the product's business; it filters this list.
                    eligibility: Eligibility::Eligible,
                })
                .collect(),
        };
        let ranking = rank(self.product, snapshot, SystemTime::now())
            .map_err(|_| NearbyError::Unavailable)?;
        let truncated = ranking.truncated || ranking.ranked.len() > limit as usize;
        Ok(NearbyResponse::Found {
            providers: ranking
                .ranked
                .iter()
                .take(limit as usize)
                .map(|key| key.provider_id().to_owned())
                .collect(),
            truncated,
            request_id,
        })
    }
}

/// The rate limits are checked before the search lock, so a refused caller never holds it.
pub struct Route {
    pub key: KeyHash,
    pub limits: std::sync::Mutex<Limits>,
    pub search: std::sync::Arc<tokio::sync::Mutex<Search>>,
}

impl Route {
    pub fn admit(&self, presented: &str) -> Result<(), NearbyError> {
        let admitted = self.key.admits(presented);
        let mut limits = self.limits.lock().map_err(|_| NearbyError::Unavailable)?;
        match admitted {
            true if limits.search() => Ok(()),
            false if limits.failed() => Err(NearbyError::Unauthorized),
            _ => Err(NearbyError::Throttled),
        }
    }
}

#[test]
fn only_the_hashed_key_is_admitted() {
    let key = "k".repeat(32);
    let hex: String = Sha256::digest(&key)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let hash = KeyHash::from_hex(&hex).unwrap();
    assert!(hash.admits(&key));
    assert!(!hash.admits(&"k".repeat(33)));
    assert!(!hash.admits(&hex));
    assert!(!hash.admits(""));
    assert!(KeyHash::from_hex("ab").is_none());
    assert!(KeyHash::from_hex(&"+f".repeat(32)).is_none());
}

#[test]
fn a_check_that_finishes_after_the_deadline_fails() {
    let soon = || Instant::now() + Duration::from_millis(50);
    assert!(matches!(by(soon(), || Ok(true)), Ok(true)));
    let slow = by(soon(), || {
        std::thread::sleep(Duration::from_millis(80));
        Ok(true)
    });
    assert!(slow.is_err());
    assert!(by::<bool>(Instant::now(), || panic!("checked after the deadline")).is_err());
}
