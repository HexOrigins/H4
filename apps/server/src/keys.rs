//! The issuer's published signing keys, refreshed on rotation and never trusted past their age limit.
use h4_auth::{AuthError, Identity, Verifier};
use h4_contracts::LocationError;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_AGE: Duration = Duration::from_secs(600);
const MIN_REFETCH: Duration = Duration::from_secs(10);

/// One cache, shared, so the health probe sees exactly what ingestion can verify with.
#[derive(Clone)]
pub struct Keys(Arc<Mutex<Cache>>);

struct Cache {
    agent: ureq::Agent,
    issuer: String,
    loaded: Option<(Verifier, Instant)>,
    attempted: Option<Instant>,
}

impl Keys {
    /// With `authority` (PEM), the issuer's certificate must be signed by it instead of a public one.
    pub fn new(issuer: String, authority: Option<Vec<u8>>) -> Result<Self, &'static str> {
        let mut config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(2)))
            .max_redirects(0)
            .https_only(issuer.starts_with("https://"))
            .proxy(None);
        if let Some(pem) = authority {
            let invalid = "invalid issuer certificate authority";
            let mut certificates = Vec::new();
            for item in ureq::tls::parse_pem(&pem) {
                if let ureq::tls::PemItem::Certificate(certificate) = item.map_err(|_| invalid)? {
                    certificates.push(certificate);
                }
            }
            if certificates.is_empty() {
                return Err(invalid);
            }
            config = config.tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::new_with_certs(&certificates))
                    .build(),
            );
        }
        Ok(Self(Arc::new(Mutex::new(Cache {
            agent: config.build().into(),
            issuer,
            loaded: None,
            attempted: None,
        }))))
    }
    /// Whether tokens can be verified now, fetching the keys if they are missing or too old.
    pub fn available(&self) -> bool {
        self.0.lock().is_ok_and(|mut cache| {
            cache.expire();
            cache.loaded.is_some()
        })
    }
    /// The outer error means no trustworthy keys are available.
    pub fn verify(&self, token: &str) -> Result<Result<Identity, AuthError>, LocationError> {
        self.0
            .lock()
            .map_err(|_| LocationError::Unavailable)?
            .verify(token)
    }
}

impl Cache {
    fn expire(&mut self) {
        if self
            .loaded
            .as_ref()
            .is_none_or(|(_, at)| at.elapsed() >= MAX_AGE)
        {
            self.loaded = None;
            self.refresh();
        }
    }
    fn refresh(&mut self) {
        // Unknown key IDs are attacker-controlled, so they cannot make this fetch often.
        if self.attempted.is_some_and(|at| at.elapsed() < MIN_REFETCH) {
            return;
        }
        self.attempted = Some(Instant::now());
        if let Some(verifier) = fetch(&self.agent, &self.issuer) {
            self.loaded = Some((verifier, Instant::now()));
        }
    }
    fn verify(&mut self, token: &str) -> Result<Result<Identity, AuthError>, LocationError> {
        self.expire();
        let verify = |loaded: &Option<(Verifier, Instant)>| {
            loaded
                .as_ref()
                .map(|(verifier, _)| verifier.verify(token))
                .ok_or(LocationError::Unavailable)
        };
        let first = verify(&self.loaded)?;
        if first != Err(AuthError::UnknownKey) {
            return Ok(first);
        }
        self.refresh();
        verify(&self.loaded)
    }
}

fn fetch(agent: &ureq::Agent, issuer: &str) -> Option<Verifier> {
    let body = agent
        .get(format!("{issuer}/.well-known/jwks.json"))
        .call()
        .ok()?
        .body_mut()
        .with_config()
        .limit(65_536)
        .read_to_string()
        .ok()?;
    Verifier::new(issuer, "authenticated", &body).ok()
}
