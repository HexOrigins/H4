use crate::{keys::Keys, limits::Limits};
use h4_adapters::{Directory, Error, LiveStore, Outcome};
use h4_auth::{AuthError, Identity, authorize};
use h4_contracts::{LocationError, LocationRequest, parse_object};
use h4_core::Product;
use h4_geo::Point;
use std::{
    sync::{Arc, Mutex},
    time::SystemTime,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// What is checked before a request may wait for the service, so that an unauthenticated or
/// over-limit caller never takes a place in its queue.
pub struct Gate {
    keys: Keys,
    limits: Mutex<Limits>,
}

impl Gate {
    pub fn new(keys: Keys) -> Arc<Self> {
        Arc::new(Self {
            keys,
            limits: Default::default(),
        })
    }
    /// Blocking: a signing-key refresh makes an HTTP request.
    pub fn admit(&self, token: &str) -> Result<Identity, LocationError> {
        let Ok(identity) = self.keys.verify(token)? else {
            return Err(self.refused(LocationError::Unauthorized));
        };
        let mut limits = self.limits.lock().map_err(|_| LocationError::Unavailable)?;
        if !limits.user(identity.user_id.as_u128()) {
            return Err(LocationError::Throttled);
        }
        Ok(identity)
    }
    /// Failed authentication and authorization share one budget.
    fn refused(&self, error: LocationError) -> LocationError {
        if self.limits.lock().is_ok_and(|mut limits| limits.failed()) {
            error
        } else {
            LocationError::Throttled
        }
    }
}

pub struct Service {
    pub gate: Arc<Gate>,
    pub directory: Directory,
    pub store: LiveStore,
    pub limits: Limits,
}

impl Service {
    /// `identity` comes from `Gate::admit`. `product` comes from the route. It selects which membership to check and grants nothing.
    pub fn update(
        &mut self,
        product: Product,
        identity: Identity,
        body: &[u8],
    ) -> Result<bool, LocationError> {
        // Looked up on every request, so revocation and sign-out apply to the next one.
        let memberships = self
            .directory
            .memberships(product, identity)
            .map_err(|_| LocationError::Unavailable)?;
        let (key, capacity) = match authorize(&memberships) {
            Ok(pair) => pair,
            Err(AuthError::Denied) => return Err(self.gate.refused(LocationError::Forbidden)),
            Err(_) => return Err(self.gate.refused(LocationError::Unauthorized)),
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
