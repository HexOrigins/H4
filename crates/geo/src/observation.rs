use std::time::{Duration, SystemTime};

#[derive(Debug, PartialEq, Eq)]
pub enum Rejection {
    InvalidAccuracy,
    Stale,
    Future,
    PoorAccuracy,
}

pub struct ObservationPolicy {
    pub max_age: Duration,
    pub max_future_skew: Duration,
    pub max_accuracy_m: f64,
}
impl Default for ObservationPolicy {
    fn default() -> Self {
        Self {
            max_age: Duration::from_secs(60),
            max_future_skew: Duration::from_secs(5),
            max_accuracy_m: 100.,
        }
    }
}
impl ObservationPolicy {
    /// Both times are absolute instants. The caller supplies the trusted clock.
    pub fn check(
        &self,
        observed_at: SystemTime,
        now: SystemTime,
        accuracy_m: f64,
    ) -> Result<(), Rejection> {
        if !(0.0..=10000.).contains(&accuracy_m) || !(0.0..=10000.).contains(&self.max_accuracy_m) {
            return Err(Rejection::InvalidAccuracy);
        }
        match now.duration_since(observed_at) {
            Ok(age) if age > self.max_age => Err(Rejection::Stale),
            Err(skew) if skew.duration() > self.max_future_skew => Err(Rejection::Future),
            _ if accuracy_m > self.max_accuracy_m => Err(Rejection::PoorAccuracy),
            _ => Ok(()),
        }
    }
}
