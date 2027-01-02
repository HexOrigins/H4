//! Blocking Redis and PostgreSQL adapters for trusted server callers. No authentication happens here.
mod coverage;
mod database;
mod directory;
pub use coverage::{Coverage, CoverageUnavailable};
pub use database::{Database, InvalidAuthority};
pub use directory::{Directory, DirectoryUnavailable};
use h4_core::{Product, ProviderKey};
use h4_geo::{ObservationPolicy, Point, Rejection};
use redis::{Connection, cmd};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    InvalidTtl,
    /// Redis is allowed to evict keys, so an absence would mean nothing.
    EvictionEnabled,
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
/// Blocking client. A connection that fails is dropped, so a late reply is never read as another
/// command's answer. A command whose connection drops is sent once more on a new one, so the call
/// after a Redis restart is still answered.
pub struct LiveStore {
    client: redis::Client,
    conn: Option<Connection>,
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
        let client = redis::Client::open(url)?;
        let conn = open(&client, ttl_seconds)?;
        Ok(Self {
            client,
            conn: Some(conn),
            ttl: ttl_seconds,
        })
    }
    /// Every command here is safe to send twice. A heartbeat that was stored before its reply was
    /// lost reports `NotNewer` when sent again.
    fn with<T>(
        &mut self,
        mut work: impl FnMut(&mut Connection) -> redis::RedisResult<T>,
    ) -> Result<T, Error> {
        if let Some(mut conn) = self.conn.take() {
            match work(&mut conn) {
                Ok(value) => {
                    self.conn = Some(conn);
                    return Ok(value);
                }
                // A timeout is not retried: Redis may be busy, and the caller has waited enough.
                Err(error) if error.is_connection_dropped() => {}
                Err(error) => return Err(error.into()),
            }
        }
        let mut conn = open(&self.client, self.ttl)?;
        let value = work(&mut conn)?;
        self.conn = Some(conn);
        Ok(value)
    }
    /// Records that updates can be accepted right now: call it about once a second, and only while
    /// updates can be authorized. Fails if Redis refuses writes. Search is unavailable once this has
    /// not succeeded for half an availability window, and warms up again afterwards. It also restores
    /// this store's settings if Redis was emptied.
    pub fn keep_alive(&mut self) -> Result<(), Error> {
        let ttl = self.ttl;
        self.with(|conn| {
            cmd("SET")
                .arg(format!("{}:probe", prefix(Product::Bhive)))
                .arg(1)
                .arg("PX")
                .arg(5000)
                .query::<()>(conn)
        })?;
        check(self.with(|conn| prepare(conn, ttl))?)?;
        for product in [Product::Bhive, Product::Recon] {
            let mut script = cmd("EVAL");
            script
                .arg(include_str!("alive.lua"))
                .arg(1)
                .arg(format!("{}:epoch", prefix(product)))
                .arg(ttl);
            self.with(|conn| script.query::<i32>(conn))?;
        }
        Ok(())
    }
}

fn check(prepared: i32) -> Result<(), Error> {
    match prepared {
        1 => Ok(()),
        2 => Err(Error::EvictionEnabled),
        _ => Err(Error::InvalidTtl),
    }
}
/// Marks both products' namespaces as this Redis process's. 1 when usable, otherwise why not.
fn prepare(conn: &mut Connection, ttl_seconds: u32) -> redis::RedisResult<i32> {
    let mut result = 1;
    for product in [Product::Bhive, Product::Recon] {
        let ns = prefix(product);
        let code = cmd("EVAL")
            .arg(include_str!("connect.lua"))
            .arg(2)
            .arg(format!("{ns}:epoch"))
            .arg(format!("{ns}:exp"))
            .arg(ttl_seconds)
            .query::<i32>(conn)?;
        // Both namespaces are visited, so each is told about a problem.
        if code != 1 {
            result = code;
        }
    }
    Ok(result)
}
fn open(client: &redis::Client, ttl_seconds: u32) -> Result<Connection, Error> {
    let timeout = Duration::from_secs(2);
    let mut conn = client.get_connection_with_timeout(timeout)?;
    conn.set_read_timeout(Some(timeout))?;
    conn.set_write_timeout(Some(timeout))?;
    check(prepare(&mut conn, ttl_seconds)?)?;
    Ok(conn)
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
        let ttl = self.ttl;
        let mut script = cmd("EVAL");
        script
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
            .arg(ttl);
        let code = self.with(|conn| script.query::<i32>(conn))?;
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
        let mut script = cmd("EVAL");
        script
            .arg(include_str!("withdraw.lua"))
            .arg(2)
            .arg(format!("{ns}:p:{id}"))
            .arg(format!("{ns}:exp"))
            .arg(id)
            .arg(self.ttl);
        self.with(|conn| script.query::<i32>(conn))?;
        Ok(())
    }
    pub fn cleanup(&mut self, product: Product, limit: u32) -> Result<usize, Error> {
        let ns = prefix(product);
        let mut script = cmd("EVAL");
        script
            .arg(include_str!("cleanup.lua"))
            .arg(1)
            .arg(format!("{ns}:exp"))
            .arg(limit.min(1000));
        self.with(|conn| script.query(conn))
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
    /// `nearby`, asking about every candidate in one call. Unavailable for one availability window
    /// after Redis starts or loses its data, because the index cannot yet say who is absent.
    /// The answers are in the order of the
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
        type Snapshot = ((u64, u64), u64, u8, Vec<Vec<String>>);
        let mut script = cmd("EVAL");
        script
            .arg(include_str!("search.lua"))
            .arg(2)
            .arg(format!("{ns}:epoch"))
            .arg(format!("{ns}:exp"))
            .arg(format!("{ns}:p:"))
            .arg(self.ttl);
        let ((sec, micro), epoch, state, rows): Snapshot = self.with(|conn| script.query(conn))?;
        match state {
            0 => {}
            1 => return Err(Error::TooManyCandidates),
            _ => return Err(Error::Unavailable),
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
