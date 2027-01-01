//! Blocking Redis and PostgreSQL adapters for trusted server callers. No authentication happens here.
mod coverage;
mod directory;
pub use coverage::{Coverage, CoverageUnavailable};
pub use directory::{Directory, DirectoryUnavailable};
use h4_core::{Product, ProviderKey};
use h4_geo::{ObservationPolicy, Point, Rejection};
use redis::{Connection, cmd};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    InvalidTtl,
    InvalidRadius,
    UnsupportedLatitude,
    Implausible,
    Rejected(Rejection),
    TooManyCandidates,
}
impl From<redis::RedisError> for Error {
    fn from(_: redis::RedisError) -> Self {
        Self::Unavailable
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Accepted,
    NotNewer,
    Expired,
}
pub struct Provider {
    pub key: ProviderKey,
    pub capacity: u16,
    pub distance_km: f64,
}
pub struct Search {
    pub providers: Vec<Provider>,
    pub truncated: bool,
    pub corrupt_rows: usize,
}
pub struct LiveStore {
    conn: Connection,
    ttl: u32,
}
fn prefix(product: Product) -> String {
    format!("h4:v2:{{{product}}}")
}
fn check_latitude(p: Point) -> Result<(), Error> {
    if p.degrees().0.abs() > 85.05112878 {
        return Err(Error::UnsupportedLatitude);
    }
    Ok(())
}
impl LiveStore {
    pub fn connect(url: &str, ttl_seconds: u32) -> Result<Self, Error> {
        if !(1..=3600).contains(&ttl_seconds) {
            return Err(Error::InvalidTtl);
        }
        let timeout = Duration::from_secs(2);
        let mut conn = redis::Client::open(url)?.get_connection_with_timeout(timeout)?;
        conn.set_read_timeout(Some(timeout))?;
        conn.set_write_timeout(Some(timeout))?;
        for product in [Product::Bhive, Product::Recon] {
            let ns = prefix(product);
            if !cmd("EVAL")
                .arg(include_str!("connect.lua"))
                .arg(2)
                .arg(format!("{ns}:epoch"))
                .arg(format!("{ns}:exp"))
                .arg(ttl_seconds)
                .query::<bool>(&mut conn)?
            {
                return Err(Error::InvalidTtl);
            }
        }
        Ok(Self {
            conn,
            ttl: ttl_seconds,
        })
    }
}

impl LiveStore {
    /// The key and free capacity must come from trusted server context.
    /// Zero capacity withdraws availability while preserving ordering.
    pub fn heartbeat(
        &mut self,
        key: &ProviderKey,
        point: Point,
        observed_at: SystemTime,
        accuracy_m: f64,
        capacity: u16,
    ) -> Result<Outcome, Error> {
        check_latitude(point)?;
        ObservationPolicy::default()
            .check(observed_at, SystemTime::now(), accuracy_m)
            .map_err(Error::Rejected)?;
        let obs = observed_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| Error::Rejected(Rejection::Stale))?
            .as_micros() as u64;
        let ns = prefix(key.product());
        let id = key.provider_id();
        let (lat, lng) = point.degrees();
        let code = cmd("EVAL")
            .arg(include_str!("heartbeat.lua"))
            .arg(3)
            .arg(format!("{ns}:epoch"))
            .arg(format!("{ns}:p:{id}"))
            .arg(format!("{ns}:exp"))
            .arg(id)
            .arg(obs)
            .arg(lat)
            .arg(lng)
            .arg(accuracy_m)
            .arg(capacity)
            .arg(self.ttl)
            .query::<i32>(&mut self.conn)?;
        match code {
            1 => Ok(Outcome::Accepted),
            0 => Ok(Outcome::NotNewer),
            -1 => Ok(Outcome::Expired),
            -3 => Err(Error::Rejected(Rejection::Future)),
            -4 => Err(Error::Implausible),
            _ => Err(Error::Unavailable),
        }
    }
    /// Removes a stored position at once, for revoked or ended authorization.
    pub fn withdraw(&mut self, key: &ProviderKey) -> Result<(), Error> {
        let ns = prefix(key.product());
        let id = key.provider_id();
        cmd("EVAL")
            .arg(include_str!("withdraw.lua"))
            .arg(2)
            .arg(format!("{ns}:p:{id}"))
            .arg(format!("{ns}:exp"))
            .arg(id)
            .arg(self.ttl)
            .query::<i32>(&mut self.conn)?;
        Ok(())
    }
    pub fn cleanup(&mut self, product: Product, limit: u32) -> Result<usize, Error> {
        let ns = prefix(product);
        Ok(cmd("EVAL")
            .arg(include_str!("cleanup.lua"))
            .arg(1)
            .arg(format!("{ns}:exp"))
            .arg(limit.min(1000))
            .query(&mut self.conn)?)
    }
    /// Caller must verify current membership, duty and consent for each scoped key.
    /// Return false for revoked or expired grants and an error for unavailable state.
    pub fn nearby(
        &mut self,
        product: Product,
        point: Point,
        radius_km: f64,
        mut authorized: impl FnMut(&ProviderKey) -> Result<bool, Error>,
    ) -> Result<Search, Error> {
        self.nearby_batch(product, point, radius_km, |keys| {
            keys.iter().map(&mut authorized).collect()
        })
    }
    /// `nearby`, asking about every candidate in one call. The answers are in the order of the
    /// keys; any other number of answers is unavailable state.
    pub fn nearby_batch(
        &mut self,
        product: Product,
        point: Point,
        radius_km: f64,
        authorized: impl FnOnce(&[ProviderKey]) -> Result<Vec<bool>, Error>,
    ) -> Result<Search, Error> {
        check_latitude(point)?;
        h4_geo::validate_radius(radius_km).map_err(|_| Error::InvalidRadius)?;
        let ns = prefix(product);
        type Snapshot = ((u64, u64), u64, bool, Vec<Vec<String>>);
        let ((sec, micro), epoch, overflow, rows): Snapshot = cmd("EVAL")
            .arg(include_str!("search.lua"))
            .arg(2)
            .arg(format!("{ns}:epoch"))
            .arg(format!("{ns}:exp"))
            .arg(format!("{ns}:p:"))
            .query(&mut self.conn)?;
        if overflow {
            return Err(Error::TooManyCandidates);
        }
        let now = sec * 1_000_000 + micro;
        let mut candidates = Vec::new();
        let mut corrupt_rows = 0;
        for row in rows {
            let Some((key, pos, obs, capacity)) = decode(product, &row) else {
                corrupt_rows += 1;
                continue;
            };
            if capacity == 0
                || obs < epoch
                || obs > now
                || now - obs >= u64::from(self.ttl.min(60)) * 1_000_000
            {
                continue;
            }
            let distance_km = point.distance_km(pos);
            if distance_km <= radius_km {
                candidates.push(Provider {
                    key,
                    capacity,
                    distance_km,
                });
            }
        }
        let keys: Vec<ProviderKey> = candidates.iter().map(|c| c.key.clone()).collect();
        let allowed = authorized(&keys)?;
        if allowed.len() != candidates.len() {
            return Err(Error::Unavailable);
        }
        let mut providers: Vec<Provider> = candidates
            .into_iter()
            .zip(allowed)
            .filter_map(|(candidate, allowed)| allowed.then_some(candidate))
            .collect();
        providers.sort_by(|a, b| {
            a.distance_km
                .total_cmp(&b.distance_km)
                .then_with(|| a.key.provider_id().cmp(b.key.provider_id()))
        });
        let truncated = providers.len() > 500;
        providers.truncate(500);
        Ok(Search {
            providers,
            truncated,
            corrupt_rows,
        })
    }
}
fn decode(product: Product, row: &[String]) -> Option<(ProviderKey, Point, u64, u16)> {
    let [id, obs, lat, lng, accuracy, capacity] = row else {
        return None;
    };
    let pos = Point::new(lat.parse().ok()?, lng.parse().ok()?).ok()?;
    check_latitude(pos).ok()?;
    if !(0.0..=ObservationPolicy::default().max_accuracy_m).contains(&accuracy.parse::<f64>().ok()?)
    {
        return None;
    }
    Some((
        ProviderKey::new(product, id).ok()?,
        pos,
        obs.parse().ok()?,
        capacity.parse().ok()?,
    ))
}
