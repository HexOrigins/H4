//! Verification of signed identity tokens and server-owned provider memberships.
use h4_core::{Product, ProviderKey};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use std::{collections::HashMap, error::Error, fmt, str::FromStr};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthError {
    Invalid,
    /// The token names a signing key that is not loaded. The caller may refresh its key set once.
    UnknownKey,
    Denied,
}
impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            match self {
                Self::Invalid | Self::UnknownKey => "invalid authentication",
                Self::Denied => "authorization denied",
            }
        )
    }
}
impl Error for AuthError {}

/// A verified signed-in user. It carries no permission by itself.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Identity {
    pub user_id: Uuid,
    /// The Supabase Auth session, so the caller can check it has not been signed out.
    pub session_id: Uuid,
}
impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Identity([REDACTED])")
    }
}

/// A fresh server-owned membership record. Never populate this from request data.
pub struct Membership {
    pub product: String,
    pub provider_id: String,
    pub role: String,
    pub active: bool,
    pub on_duty: bool,
    pub consent: bool,
    pub capacity: u16,
    /// Earliest expiry of the duty session, location consent and sign-in session.
    pub valid_until: u64,
}

/// Grants access only for exactly one membership that is current in every respect.
pub fn authorize(memberships: &[Membership]) -> Result<(ProviderKey, u16), AuthError> {
    let [membership] = memberships else {
        return Err(AuthError::Denied);
    };
    if !membership.active
        || membership.role != "provider"
        || membership.valid_until <= jsonwebtoken::get_current_timestamp()
        || !membership.on_duty
        || !membership.consent
        || membership.capacity == 0
    {
        return Err(AuthError::Denied);
    }
    let product = Product::from_str(&membership.product).map_err(|_| AuthError::Denied)?;
    let provider =
        ProviderKey::new(product, &membership.provider_id).map_err(|_| AuthError::Denied)?;
    Ok((provider, membership.capacity))
}

#[derive(Deserialize)]
struct Claims {
    exp: u64,
    sub: String,
    role: String,
    session_id: String,
    #[serde(default)]
    is_anonymous: bool,
}
#[derive(Deserialize)]
struct Jwks {
    keys: Vec<Jwk>,
}
#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: String,
    alg: String,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
    /// Private key material must never be published.
    d: Option<String>,
    #[serde(default, rename = "use")]
    key_use: Option<String>,
    #[serde(default)]
    key_ops: Option<Vec<String>>,
}

pub struct Verifier {
    keys: HashMap<String, (Algorithm, DecodingKey)>,
    issuer: String,
    audience: String,
}
fn decoding_key(jwk: &Jwk) -> Option<(Algorithm, DecodingKey)> {
    if jwk.kid.is_empty()
        || jwk.d.is_some()
        || jwk.key_use.as_deref().is_some_and(|u| u != "sig")
        || jwk
            .key_ops
            .as_ref()
            .is_some_and(|ops| ops.len() != 1 || ops[0] != "verify")
    {
        return None;
    }
    match (jwk.kty.as_str(), jwk.alg.as_str()) {
        ("RSA", "RS256") => Some((
            Algorithm::RS256,
            DecodingKey::from_rsa_components(jwk.n.as_deref()?, jwk.e.as_deref()?).ok()?,
        )),
        ("EC", "ES256") if jwk.crv.as_deref() == Some("P-256") => Some((
            Algorithm::ES256,
            DecodingKey::from_ec_components(jwk.x.as_deref()?, jwk.y.as_deref()?).ok()?,
        )),
        _ => None,
    }
}
impl Verifier {
    /// Builds from a published JWKS. Any symmetric, private or malformed key rejects the whole set.
    pub fn new(issuer: &str, audience: &str, jwks: &str) -> Result<Self, AuthError> {
        if issuer.is_empty() || audience.is_empty() {
            return Err(AuthError::Invalid);
        }
        let set: Jwks = serde_json::from_str(jwks).map_err(|_| AuthError::Invalid)?;
        let mut keys = HashMap::new();
        for jwk in set.keys {
            let key = decoding_key(&jwk).ok_or(AuthError::Invalid)?;
            if keys.insert(jwk.kid, key).is_some() {
                return Err(AuthError::Invalid);
            }
        }
        if keys.is_empty() {
            return Err(AuthError::Invalid);
        }
        Ok(Self {
            keys,
            issuer: issuer.into(),
            audience: audience.into(),
        })
    }
    /// Verifies a Supabase Auth access token for a signed-in, non-anonymous user.
    pub fn verify(&self, token: &str) -> Result<Identity, AuthError> {
        let header = decode_header(token).map_err(|_| AuthError::Invalid)?;
        let kid = header.kid.ok_or(AuthError::Invalid)?;
        let (algorithm, key) = self.keys.get(&kid).ok_or(AuthError::UnknownKey)?;
        if header.alg != *algorithm {
            return Err(AuthError::Invalid);
        }
        let mut validation = Validation::new(*algorithm);
        validation.set_issuer(&[&self.issuer]);
        validation.set_audience(&[&self.audience]);
        // Supabase Auth omits nbf; it is still enforced when present.
        validation.set_required_spec_claims(&["exp", "sub", "iss", "aud"]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        let claims = decode::<Claims>(token, key, &validation)
            .map_err(|_| AuthError::Invalid)?
            .claims;
        if claims.exp <= jsonwebtoken::get_current_timestamp()
            || claims.role != "authenticated"
            || claims.is_anonymous
        {
            return Err(AuthError::Invalid);
        }
        Ok(Identity {
            user_id: Uuid::parse_str(&claims.sub).map_err(|_| AuthError::Invalid)?,
            session_id: Uuid::parse_str(&claims.session_id).map_err(|_| AuthError::Invalid)?,
        })
    }
}
