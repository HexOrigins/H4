"""Observation acceptance policy for live provider positions.

Thresholds are policy defaults, documented in docs/geo-contracts.md, and are not derived from field data.
"""
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from enum import StrEnum

from h4.geo.models import LocationUpdate


class RejectReason(StrEnum):
    STALE = "stale"
    FUTURE = "future"
    POOR_ACCURACY = "poor_accuracy"


class ObservationRejected(ValueError):
    def __init__(self, reason: RejectReason):
        super().__init__(reason.value)
        self.reason = reason


@dataclass(frozen=True)
class ObservationPolicy:
    max_age: timedelta = timedelta(seconds=60)
    max_future_skew: timedelta = timedelta(seconds=5)
    max_accuracy_m: float = 100.0


DEFAULT_POLICY = ObservationPolicy()


def check_observation(
    update: LocationUpdate, now: datetime | None = None, policy: ObservationPolicy = DEFAULT_POLICY
) -> None:
    """Raise ObservationRejected if the observation is too old, from the future, or too imprecise."""
    now = now or datetime.now(UTC)
    age = now - update.observed_at
    if age > policy.max_age:
        raise ObservationRejected(RejectReason.STALE)
    if -age > policy.max_future_skew:
        raise ObservationRejected(RejectReason.FUTURE)
    if update.accuracy_m > policy.max_accuracy_m:
        raise ObservationRejected(RejectReason.POOR_ACCURACY)
