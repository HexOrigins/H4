import random
from datetime import UTC, datetime, timedelta

import pytest
from pydantic import ValidationError

from h4.geo.index import distance_km
from h4.geo.models import Coordinates, LocationUpdate, Product
from h4.geo.validation import (
    ObservationPolicy,
    ObservationRejected,
    RejectReason,
    check_observation,
)
from h4.location.store import MemoryLocationStore

NOW = datetime(2026, 10, 21, 12, 0, 0, tzinfo=UTC)
HERE = Coordinates(lat=26.1224, lng=-80.1373)


def update(offset_s=0.0, accuracy=10.0, product=Product.BHIVE, provider="p1", position=HERE):
    return LocationUpdate(product=product, provider_id=provider, position=position,
                          observed_at=NOW + timedelta(seconds=offset_s), accuracy_m=accuracy)


@pytest.mark.parametrize("offset", [0, -60, 5])
def test_boundary_values_are_accepted(offset):
    check_observation(update(offset), NOW)


@pytest.mark.parametrize(("offset", "reason"), [
    (-60.001, RejectReason.STALE), (-3600, RejectReason.STALE),
    (5.001, RejectReason.FUTURE), (3600, RejectReason.FUTURE),
])
def test_stale_and_future_rejected(offset, reason):
    with pytest.raises(ObservationRejected) as info:
        check_observation(update(offset), NOW)
    assert info.value.reason is reason


def test_accuracy_threshold():
    check_observation(update(accuracy=100), NOW)
    with pytest.raises(ObservationRejected) as info:
        check_observation(update(accuracy=100.1), NOW)
    assert info.value.reason is RejectReason.POOR_ACCURACY
    check_observation(update(accuracy=500), NOW, ObservationPolicy(max_accuracy_m=1000))


@pytest.mark.parametrize("accuracy", [-1, float("nan"), float("inf"), 10001])
def test_model_rejects_invalid_accuracy(accuracy):
    with pytest.raises(ValidationError):
        update(accuracy=accuracy)


def test_naive_timestamp_rejected_and_offsets_normalized():
    with pytest.raises(ValidationError):
        LocationUpdate(product=Product.BHIVE, provider_id="p", position=HERE,
                       observed_at=datetime(2026, 10, 21, 12, 0, 0), accuracy_m=5)
    est = datetime(2026, 10, 21, 8, 0, 0, tzinfo=timezone_offset(-4))
    assert LocationUpdate(product=Product.BHIVE, provider_id="p", position=HERE,
                          observed_at=est, accuracy_m=5).observed_at == NOW


def timezone_offset(hours):
    from datetime import timezone
    return timezone(timedelta(hours=hours))


@pytest.mark.asyncio
async def test_nearby_returns_raw_gps_not_cell_center():
    store = MemoryLocationStore(ttl_seconds=60, resolution=9)
    raw = Coordinates(lat=26.12241234, lng=-80.13731234)
    assert await store.update(update(position=raw))
    [found] = await store.nearby(Product.BHIVE, HERE, 1, now=NOW)
    assert (found.position.lat, found.position.lng) == (raw.lat, raw.lng)


@pytest.mark.asyncio
async def test_same_provider_id_isolated_between_products_and_cells():
    store = MemoryLocationStore(resolution=9)
    far = Coordinates(lat=26.3, lng=-80.1)
    await store.update(update(product=Product.BHIVE, provider="same"))
    await store.update(update(product=Product.RECON, provider="same", position=far))
    bhive = await store.nearby(Product.BHIVE, HERE, 1, now=NOW)
    recon_here = await store.nearby(Product.RECON, HERE, 1, now=NOW)
    recon_far = await store.nearby(Product.RECON, far, 1, now=NOW)
    assert [p.product for p in bhive] == [Product.BHIVE]
    assert recon_here == [] and [p.product for p in recon_far] == [Product.RECON]


@pytest.mark.asyncio
async def test_provider_movement_relocates_index_entry():
    store = MemoryLocationStore(resolution=9)
    moved = Coordinates(lat=26.2, lng=-80.1)
    await store.update(update(0))
    await store.update(update(1, position=moved))
    assert await store.nearby(Product.BHIVE, HERE, 1, now=NOW + timedelta(seconds=2)) == []
    assert len(await store.nearby(Product.BHIVE, moved, 1, now=NOW + timedelta(seconds=2))) == 1


@pytest.mark.asyncio
@pytest.mark.parametrize("radius", [0, -5, float("nan"), float("inf"), 101])
async def test_store_rejects_bad_radius(radius):
    with pytest.raises(ValueError):
        await MemoryLocationStore().nearby(Product.BHIVE, HERE, radius, now=NOW)


@pytest.mark.asyncio
async def test_exact_radius_boundary_inclusive():
    store = MemoryLocationStore(resolution=9)
    other = Coordinates(lat=26.1324, lng=-80.1373)
    await store.update(update(position=other))
    exact = distance_km(HERE, other)
    assert len(await store.nearby(Product.BHIVE, HERE, exact, now=NOW)) == 1
    assert await store.nearby(Product.BHIVE, HERE, exact * 0.999, now=NOW) == []


@pytest.mark.asyncio
@pytest.mark.parametrize("radius", [2.0, 30.0, 100.0])
async def test_h3_pruned_search_matches_brute_force(radius):
    rng = random.Random(7)
    store = MemoryLocationStore(resolution=9)
    providers = {}
    for i in range(300):
        pos = Coordinates(lat=26.1 + rng.uniform(-0.4, 0.4), lng=-80.1 + rng.uniform(-0.4, 0.4))
        providers[f"p{i}"] = pos
        await store.update(update(provider=f"p{i}", position=pos))
    expected = sorted(p for p, pos in providers.items() if distance_km(HERE, pos) <= radius)
    got = sorted(r.provider_id for r in await store.nearby(Product.BHIVE, HERE, radius, now=NOW))
    assert got == expected and len(expected) > 0
