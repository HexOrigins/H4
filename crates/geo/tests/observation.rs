use h4_geo::{ObservationPolicy, Rejection};
use std::time::{Duration, UNIX_EPOCH};
#[test]
fn observation_limits() {
    let now = UNIX_EPOCH + Duration::from_secs(1000);
    let policy = ObservationPolicy::default();
    let check = |offset, accuracy| {
        policy.check(
            now + Duration::from_millis(offset) - Duration::from_secs(60),
            now,
            accuracy,
        )
    };
    assert_eq!(check(0, 100.), Ok(()));
    assert_eq!(check(65000, 0.), Ok(()));
    assert_eq!(check(65001, 0.), Err(Rejection::Future));
    assert_eq!(
        policy.check(now - Duration::from_millis(60001), now, 10.),
        Err(Rejection::Stale)
    );
    assert_eq!(check(1, 100.01), Err(Rejection::PoorAccuracy));
    for bad in [f64::NAN, f64::INFINITY, -1., 10001.] {
        assert_eq!(check(0, bad), Err(Rejection::InvalidAccuracy));
    }
}
