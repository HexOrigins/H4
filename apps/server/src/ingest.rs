use crate::{keys::Keys, limits::Limits};
use h4_adapters::{Directory, Error, LiveStore, Outcome};
use h4_auth::{AuthError, authorize};
use h4_contracts::{LocationError, LocationRequest, parse_object};
use h4_core::Product;
use h4_geo::Point;
use std::time::SystemTime;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct Service {
    pub keys: Keys,
    pub directory: Directory,
    pub store: LiveStore,
    pub limits: Limits,
}

impl Service {
    fn refused(&mut self, error: LocationError) -> LocationError {
        if self.limits.failed() {
            error
        } else {
            LocationError::Throttled
        }
    }
    /// `product` comes from the route. It selects which membership to check and grants nothing.
    pub fn update(
        &mut self,
        product: Product,
        token: &str,
        body: &[u8],
    ) -> Result<bool, LocationError> {
        let identity = match self.keys.verify(token)? {
            Ok(identity) => identity,
            Err(_) => return Err(self.refused(LocationError::Unauthorized)),
        };
        if !self.limits.user(identity.user_id.as_u128()) {
            return Err(LocationError::Throttled);
        }
        // Looked up on every request, so revocation and sign-out apply to the next one.
        let memberships = self
            .directory
            .memberships(product, identity)
            .map_err(|_| LocationError::Unavailable)?;
        let (key, capacity) = match authorize(&memberships) {
            Ok(pair) => pair,
            Err(AuthError::Denied) => return Err(self.refused(LocationError::Forbidden)),
            Err(_) => return Err(self.refused(LocationError::Unauthorized)),
        };
        if !self.limits.update(&key) {
            return Err(LocationError::Throttled);
        }
        let input: LocationRequest = parse_object(body).ok_or(LocationError::InvalidObservation)?;
        let point =
            Point::new(input.lat, input.lng).map_err(|_| LocationError::InvalidObservation)?;
        let observed = OffsetDateTime::parse(&input.observed_at, &Rfc3339)
            .map_err(|_| LocationError::InvalidObservation)?;
        match self.store.heartbeat(
            &key,
            point,
            SystemTime::from(observed),
            input.accuracy_m,
            capacity,
        ) {
            Ok(Outcome::Accepted) => Ok(true),
            Ok(Outcome::NotNewer) => Ok(false),
            // Taken before the current Redis epoch, or already too old to be shown.
            Ok(Outcome::Expired) => Err(LocationError::InvalidObservation),
            Err(error) => Err(refusal(&error)),
        }
    }
}

/// Only a fault in the observation is the caller's; anything else is worth retrying.
fn refusal(error: &Error) -> LocationError {
    match error {
        Error::Rejected(_) | Error::Implausible | Error::UnsupportedLatitude => {
            LocationError::InvalidObservation
        }
        _ => LocationError::Unavailable,
    }
}

#[test]
fn a_store_fault_is_not_blamed_on_the_observation() {
    for error in [
        Error::Unavailable,
        Error::EvictionEnabled,
        Error::InvalidTtl,
    ] {
        assert_eq!(refusal(&error).status(), 503);
    }
    assert_eq!(refusal(&Error::Implausible).status(), 422);
}
