//! Version 1 of the H4 location and nearby-provider API: the one definition of what goes over the wire.
//!
//! `apps/server` uses these types directly, and `packages/contracts` is generated from them.
//! After a change here, regenerate with `H4_WRITE_CONTRACT=1 cargo test -p h4-contracts`.
use h4_core::Product;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

#[cfg(test)]
mod typescript;

/// The path segment of every route described here.
pub const VERSION: &str = "v1";
/// Required on requests, exactly once and without parameters, and sent on every response.
pub const CONTENT_TYPE: &str = "application/json";
/// The token follows this in the one `Authorization` header.
pub const AUTHORIZATION_PREFIX: &str = "Bearer ";
/// Sent on every response of these routes; equals `request_id` in the body.
pub const REQUEST_ID_HEADER: &str = "x-request-id";
/// Sent on every response of these routes.
pub const CACHE_CONTROL: &str = "no-store";
pub const MAX_BODY_BYTES: usize = 2048;
pub const MAX_TOKEN_BYTES: usize = 4096;
/// The `Retry-After` value sent with every 429.
pub const RETRY_AFTER_SECONDS: u32 = 2;

/// `POST` here. The route names the product whose membership is checked; it grants nothing.
pub const fn location_path(product: Product) -> &'static str {
    match product {
        Product::Bhive => "/v1/bhive/locations",
        Product::Recon => "/v1/recon/locations",
    }
}

/// Reads a request body, which must be one JSON object. Serde alone would also take a struct as an
/// array of its fields in order.
pub fn parse_object<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    if body.trim_ascii_start().first() != Some(&b'{') {
        return None;
    }
    serde_json::from_slice(body).ok()
}

/// `POST` here, from a product backend only, with that product's key. A provider's token is refused.
pub const fn nearby_path(product: Product) -> &'static str {
    match product {
        Product::Bhive => "/v1/bhive/providers/nearby",
        Product::Recon => "/v1/recon/providers/nearby",
    }
}

/// A product key is this many characters of `A-Z a-z 0-9 . _ ~ + / = -`.
pub const MIN_PRODUCT_KEY_BYTES: usize = 32;
pub const MAX_PRODUCT_KEY_BYTES: usize = 256;
pub const MAX_NEARBY_RADIUS_M: f64 = 50_000.0;
pub const DEFAULT_NEARBY_LIMIT: u32 = 50;
pub const MAX_NEARBY_LIMIT: u32 = 500;

/// The request body of the nearby route. Query strings and unknown fields are refused.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct NearbyRequest {
    pub lat: f64,
    pub lng: f64,
    /// Straight-line radius in metres, above 0 and at most [`MAX_NEARBY_RADIUS_M`].
    pub radius_m: f64,
    /// From 1 to [`MAX_NEARBY_LIMIT`]; [`DEFAULT_NEARBY_LIMIT`] when left out.
    #[cfg_attr(test, ts(optional))]
    pub limit: Option<u32>,
}

/// The body of a 200 from the nearby route. It carries no position or distance.
#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub enum NearbyResponse {
    Found {
        /// Provider references, closest first. The product filters for qualifications and assigns.
        providers: Vec<String>,
        /// More providers matched than were returned.
        truncated: bool,
        request_id: String,
    },
    /// The point is outside every market of this product, so no search was made.
    OutsideCoverage { request_id: String },
}

/// The request body. Query strings and unknown fields are refused.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LocationRequest {
    pub lat: f64,
    pub lng: f64,
    pub accuracy_m: f64,
    /// RFC 3339 with an explicit offset.
    pub observed_at: String,
}

/// The body of a 200.
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LocationAccepted {
    /// False for a duplicate or older observation, which changes nothing.
    pub accepted: bool,
    pub request_id: String,
}

/// The body of every error status in [`LocationError`] and [`NearbyError`].
#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct LocationRefused {
    pub request_id: String,
}

macro_rules! errors {
    ($(#[$enum_doc:meta])* $type:ident { $($(#[$doc:meta])* $name:ident = $status:literal $code:literal,)* }) => {
        $(#[$enum_doc])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $type {
            $($(#[$doc])* $name,)*
        }
        impl $type {
            pub const ALL: &[Self] = &[$(Self::$name,)*];
            pub const fn status(self) -> u16 {
                match self { $(Self::$name => $status,)* }
            }
            /// A stable name for clients. It is not sent over the wire.
            pub const fn code(self) -> &'static str {
                match self { $(Self::$name => $code,)* }
            }
        }
    };
}
errors! {
    /// Every error status the location routes answer with. An unknown route (404) or method (405)
    /// never reaches them and has no body.
    LocationError {
        /// The URL has a query string.
        BadRequest = 400 "bad_request",
        /// The token is missing, malformed or not verified.
        Unauthorized = 401 "unauthorized",
        /// No current membership, duty, consent or capacity for this product.
        Forbidden = 403 "forbidden",
        /// The body did not arrive in time.
        Timeout = 408 "timeout",
        /// The body is over [`MAX_BODY_BYTES`] or could not be read.
        TooLarge = 413 "too_large",
        /// `Content-Type` is not exactly [`CONTENT_TYPE`].
        UnsupportedContentType = 415 "unsupported_content_type",
        /// The body or observation is invalid, stale or inaccurate.
        InvalidObservation = 422 "invalid_observation",
        /// A rate limit was reached, including the one on failed authentication.
        Throttled = 429 "throttled",
        /// The server is busy, or keys or storage are unavailable.
        Unavailable = 503 "unavailable",
    }
}
errors! {
    /// Every error status the nearby routes answer with. None of them means "nobody is nearby".
    NearbyError {
        /// The URL has a query string.
        BadRequest = 400 "bad_request",
        /// The product key is missing or is not this product's key.
        Unauthorized = 401 "unauthorized",
        /// The body did not arrive in time.
        Timeout = 408 "timeout",
        /// The body is over [`MAX_BODY_BYTES`] or could not be read.
        TooLarge = 413 "too_large",
        /// `Content-Type` is not exactly [`CONTENT_TYPE`].
        UnsupportedContentType = 415 "unsupported_content_type",
        /// The body is not a valid [`NearbyRequest`].
        InvalidRequest = 422 "invalid_request",
        /// A rate limit was reached, including the one on failed authentication.
        Throttled = 429 "throttled",
        /// The server is busy, or coverage, live state or authorization could not be established.
        Unavailable = 503 "unavailable",
    }
}
