//! Shared domain value types. These types do not authenticate identities.
use std::{error::Error, fmt, str::FromStr};

/// A product namespace, matching the legacy API's product values.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Product {
    Bhive,
    Recon,
}

impl Product {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bhive => "BHIVE",
            Self::Recon => "RECON",
        }
    }
}

impl fmt::Display for Product {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The supplied product value is not recognized.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductParseError;

impl fmt::Display for ProductParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unrecognized product")
    }
}
impl Error for ProductParseError {}

impl FromStr for Product {
    type Err = ProductParseError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "BHIVE" => Ok(Self::Bhive),
            "RECON" => Ok(Self::Recon),
            _ => Err(ProductParseError),
        }
    }
}

/// A validated provider identifier paired with its product namespace.
#[derive(Clone, Eq, Hash, PartialEq)]
pub struct ProviderKey {
    product: Product,
    provider_id: String,
}

impl ProviderKey {
    pub fn new(product: Product, provider_id: impl Into<String>) -> Result<Self, ProviderKeyError> {
        let provider_id = provider_id.into();
        if provider_id.is_empty()
            || provider_id.len() > 128
            || !provider_id.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-')
            })
        {
            return Err(ProviderKeyError::InvalidProviderId);
        }
        Ok(Self {
            product,
            provider_id,
        })
    }

    pub const fn product(&self) -> Product {
        self.product
    }

    pub fn provider_id(&self) -> &str {
        &self.provider_id
    }
}

impl fmt::Debug for ProviderKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderKey")
            .field("product", &self.product)
            .field("provider_id", &"[REDACTED]")
            .finish()
    }
}

/// The provider identifier does not meet the API's format constraints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderKeyError {
    InvalidProviderId,
}

impl fmt::Display for ProviderKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid provider identifier")
    }
}
impl Error for ProviderKeyError {}
