use h4_core::{Product, ProviderKey};
use h4_matching::{
    Candidate, Eligibility, Exclusion, ExclusionReason, MAX_SEARCH_AGE, Rejection, Snapshot, rank,
};
use std::time::{Duration, SystemTime};

const NOW: SystemTime = SystemTime::UNIX_EPOCH;

fn key(id: &str) -> ProviderKey {
    ProviderKey::new(Product::Bhive, id).unwrap()
}

fn candidate(id: &str, km: f64) -> Candidate {
    Candidate {
        key: key(id),
        free_capacity: 1,
        straight_line_km: km,
        eligibility: Eligibility::Eligible,
    }
}

fn snapshot(candidates: Vec<Candidate>) -> Snapshot {
    Snapshot {
        searched_at: NOW,
        truncated: false,
        candidates,
    }
}

#[test]
fn nearest_first_and_ties_by_id_in_any_input_order() {
    let rows = [("c", 2.0), ("b", 1.0), ("d", 0.5), ("a", 2.0)];
    for turn in 0..rows.len() {
        let mut rows = rows.to_vec();
        rows.rotate_left(turn);
        let candidates = rows.iter().map(|&(id, km)| candidate(id, km)).collect();
        let result = rank(Product::Bhive, snapshot(candidates), NOW).unwrap();
        assert_eq!(result.ranked, ["d", "b", "a", "c"].map(key));
    }
}

#[test]
fn capacity_does_not_change_the_order() {
    let mut far = candidate("far", 2.0);
    far.free_capacity = 100;
    let result = rank(
        Product::Bhive,
        snapshot(vec![far, candidate("near", 1.0)]),
        NOW,
    )
    .unwrap();
    assert_eq!(result.ranked, ["near", "far"].map(key));
}

#[test]
fn exclusions_are_explained_and_ordered_by_id() {
    let mut unknown = candidate("z", 0.0);
    unknown.eligibility = Eligibility::Unknown;
    let mut full = candidate("m", 0.1);
    full.free_capacity = 0;
    let mut refused = candidate("a", 9.0);
    refused.eligibility = Eligibility::Ineligible;
    refused.free_capacity = 0;
    let mut input = snapshot(vec![unknown, full, refused, candidate("ok", 5.0)]);
    input.truncated = true;
    let result = rank(Product::Bhive, input, NOW).unwrap();
    assert_eq!(result.ranked, [key("ok")]);
    assert!(result.truncated);
    assert_eq!(
        result.excluded,
        [
            ("a", ExclusionReason::Ineligible),
            ("m", ExclusionReason::NoFreeCapacity),
            ("z", ExclusionReason::EligibilityUnknown),
        ]
        .map(|(id, reason)| Exclusion {
            key: key(id),
            reason
        })
    );
    // Neither identifiers nor distances reach debug output.
    let debug = format!("{result:?}");
    assert!(!debug.contains("\"ok\"") && !debug.contains("5.0"));
}

#[test]
fn stale_and_future_searches_are_refused() {
    let at = |now| rank(Product::Bhive, snapshot(vec![candidate("a", 1.0)]), now);
    assert!(at(NOW + MAX_SEARCH_AGE).is_ok());
    assert_eq!(
        at(NOW + MAX_SEARCH_AGE + Duration::from_nanos(1)),
        Err(Rejection::StaleSearch)
    );
    assert_eq!(
        at(NOW - Duration::from_nanos(1)),
        Err(Rejection::FutureSearch)
    );
}

#[test]
fn one_bad_candidate_refuses_the_whole_snapshot() {
    let refuse = |bad: Candidate| {
        rank(
            Product::Bhive,
            snapshot(vec![candidate("good", 1.0), bad]),
            NOW,
        )
        .unwrap_err()
    };
    let mut foreign = candidate("x", 1.0);
    foreign.key = ProviderKey::new(Product::Recon, "x").unwrap();
    // An excluded candidate of another product is refused too.
    foreign.eligibility = Eligibility::Ineligible;
    assert_eq!(refuse(foreign), Rejection::ProductMismatch);
    let mut twice = candidate("good", 2.0);
    twice.eligibility = Eligibility::Ineligible;
    assert_eq!(refuse(twice), Rejection::DuplicateCandidate);
    for km in [f64::NAN, f64::INFINITY, -1.0, -0.0] {
        assert_eq!(refuse(candidate("x", km)), Rejection::InvalidDistance);
    }
}
