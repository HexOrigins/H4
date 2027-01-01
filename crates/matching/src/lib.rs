//! Eligibility filtering and deterministic ranking for one product. Pure: no
//! clock, storage or network. Ranking is not assignment and reserves nothing.
//! Distance is straight-line only, never road distance or travel time.
use h4_core::{Product, ProviderKey};
use std::{
    collections::HashSet,
    error::Error,
    fmt,
    time::{Duration, SystemTime},
};

/// Oldest availability search that may still be ranked. Provisional default.
pub const MAX_SEARCH_AGE: Duration = Duration::from_secs(5);

/// The product's own verdict on qualifications and business policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Eligibility {
    Eligible,
    Ineligible,
    /// The product could not decide. The candidate is not ranked.
    Unknown,
}

/// One provider from a trusted server search. No `Debug`: distance is sensitive.
pub struct Candidate {
    pub key: ProviderKey,
    pub free_capacity: u16,
    pub straight_line_km: f64,
    pub eligibility: Eligibility,
}

/// The candidates of one availability search.
pub struct Snapshot {
    /// Trusted server time taken just before the search started.
    pub searched_at: SystemTime,
    /// The search dropped providers beyond its result limit.
    pub truncated: bool,
    pub candidates: Vec<Candidate>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExclusionReason {
    Ineligible,
    EligibilityUnknown,
    NoFreeCapacity,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Exclusion {
    pub key: ProviderKey,
    pub reason: ExclusionReason,
}

/// Carries no position or distance.
#[derive(Debug, Eq, PartialEq)]
pub struct Ranking {
    /// Best first.
    pub ranked: Vec<ProviderKey>,
    /// Ordered by provider ID, so the order says nothing about distance.
    pub excluded: Vec<Exclusion>,
    /// Copied from the snapshot. An empty `ranked` then does not mean that no
    /// eligible provider exists in the search area.
    pub truncated: bool,
}

/// The whole snapshot is refused. Nothing is partially ranked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    StaleSearch,
    FutureSearch,
    ProductMismatch,
    DuplicateCandidate,
    InvalidDistance,
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::StaleSearch => "availability search is too old",
            Self::FutureSearch => "availability search time is in the future",
            Self::ProductMismatch => "candidate belongs to another product",
            Self::DuplicateCandidate => "candidate appears more than once",
            Self::InvalidDistance => "candidate distance is invalid",
        })
    }
}
impl Error for Rejection {}

/// Ranks eligible candidates with free capacity by straight-line distance, then
/// by provider ID. `product` and `now` come from trusted server context.
pub fn rank(product: Product, snapshot: Snapshot, now: SystemTime) -> Result<Ranking, Rejection> {
    let age = now
        .duration_since(snapshot.searched_at)
        .map_err(|_| Rejection::FutureSearch)?;
    if age > MAX_SEARCH_AGE {
        return Err(Rejection::StaleSearch);
    }
    let mut seen = HashSet::new();
    for candidate in &snapshot.candidates {
        if candidate.key.product() != product {
            return Err(Rejection::ProductMismatch);
        }
        if !seen.insert(candidate.key.provider_id()) {
            return Err(Rejection::DuplicateCandidate);
        }
        let km = candidate.straight_line_km;
        if !km.is_finite() || km.is_sign_negative() {
            return Err(Rejection::InvalidDistance);
        }
    }

    let mut eligible = Vec::new();
    let mut excluded = Vec::new();
    for candidate in snapshot.candidates {
        let reason = match candidate.eligibility {
            Eligibility::Ineligible => ExclusionReason::Ineligible,
            Eligibility::Unknown => ExclusionReason::EligibilityUnknown,
            Eligibility::Eligible if candidate.free_capacity == 0 => {
                ExclusionReason::NoFreeCapacity
            }
            Eligibility::Eligible => {
                eligible.push(candidate);
                continue;
            }
        };
        excluded.push(Exclusion {
            key: candidate.key,
            reason,
        });
    }
    eligible.sort_by(|a, b| {
        a.straight_line_km
            .total_cmp(&b.straight_line_km)
            .then_with(|| a.key.provider_id().cmp(b.key.provider_id()))
    });
    excluded.sort_by(|a, b| a.key.provider_id().cmp(b.key.provider_id()));
    Ok(Ranking {
        ranked: eligible.into_iter().map(|c| c.key).collect(),
        excluded,
        truncated: snapshot.truncated,
    })
}
