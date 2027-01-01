"""Deterministic synthetic provider simulation for tests and benchmarks. Never uses real people or locations.

Both products deliberately reuse the same provider IDs (`synthetic-000`...) at different positions, so any
cross-product leak shows up immediately.
"""
import random
from dataclasses import dataclass
from datetime import datetime, timedelta

from h4.geo.models import Coordinates, LocationUpdate, Product
from h4.location.store import LiveLocationStore

CENTER = Coordinates(lat=26.0, lng=-80.2)  # arbitrary South Florida point
SPREAD_DEG = 0.15
STEP_DEG = 0.01


@dataclass(frozen=True)
class SimulationResult:
    updates_attempted: int
    updates_accepted: int
    final_positions: dict[tuple[Product, str], Coordinates]


def provider_ids(per_product: int) -> list[str]:
    return [f"synthetic-{i:03d}" for i in range(per_product)]


async def run_simulation(store: LiveLocationStore, now: datetime, seed: int = 20261022,
                         per_product: int = 50, steps: int = 5) -> SimulationResult:
    """Place `per_product` providers in each product, then move every provider `steps` times.

    Observation times are 1 s apart and end at `now`, so the final positions are the freshest observations.
    """
    rng = random.Random(seed)
    positions: dict[tuple[Product, str], Coordinates] = {}
    for product in (Product.BHIVE, Product.RECON):
        for pid in provider_ids(per_product):
            positions[(product, pid)] = Coordinates(
                lat=CENTER.lat + rng.uniform(-SPREAD_DEG, SPREAD_DEG),
                lng=CENTER.lng + rng.uniform(-SPREAD_DEG, SPREAD_DEG))
    attempted = accepted = 0
    for step in range(steps + 1):
        observed_at = now - timedelta(seconds=steps - step)
        for key, position in list(positions.items()):
            if step > 0:
                position = Coordinates(lat=position.lat + rng.uniform(-STEP_DEG, STEP_DEG),
                                       lng=position.lng + rng.uniform(-STEP_DEG, STEP_DEG))
                positions[key] = position
            product, pid = key
            attempted += 1
            accepted += await store.update(LocationUpdate(
                product=product, provider_id=pid, position=position, observed_at=observed_at, accuracy_m=8.0))
    return SimulationResult(attempted, accepted, positions)
