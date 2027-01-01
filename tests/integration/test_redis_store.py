"""Redis LiveLocationStore against the local container. Skips (never silently passes) if Redis is unreachable."""
import asyncio
import random
import shutil
import subprocess
import time
from datetime import UTC, datetime, timedelta

import pgutil
import pytest
import redis.asyncio as aioredis
from conftest import REDIS_URL
from pgutil import ROOT

from h4.geo.index import distance_km
from h4.geo.models import Coordinates, LocationUpdate, Product
from h4.location.redis_store import (
    REDIS_GEO_MAX_LAT,
    LocationStoreUnavailable,
    RedisLocationStore,
    UnsupportedLatitude,
)
from h4.location.simulation import CENTER, provider_ids, run_simulation
from h4.location.store import MemoryLocationStore

HERE = Coordinates(lat=26.1224, lng=-80.1373)


def _destination(lat, lng, bearing_deg, dist_km):
    import math
    r = 6371.0088
    d, b = dist_km / r, math.radians(bearing_deg)
    p1, l1 = math.radians(lat), math.radians(lng)
    p2 = math.asin(math.sin(p1) * math.cos(d) + math.cos(p1) * math.sin(d) * math.cos(b))
    l2 = l1 + math.atan2(math.sin(b) * math.sin(d) * math.cos(p1), math.cos(d) - math.sin(p1) * math.sin(p2))
    return math.degrees(p2), (math.degrees(l2) + 540) % 360 - 180


def fresh() -> datetime:
    return datetime.now(UTC)


def upd(product=Product.BHIVE, provider="p1", position=HERE, observed_at=None, accuracy=10.0):
    return LocationUpdate(product=product, provider_id=provider, position=position,
                          observed_at=observed_at or fresh(), accuracy_m=accuracy)


@pytest.fixture
def store(redis_client, namespace):
    return RedisLocationStore(redis_client, ttl_seconds=60, namespace=namespace)


# -- basics, ordering, isolation ---------------------------------------------------------------------------
async def test_update_then_nearby_returns_raw_gps(store):
    raw = Coordinates(lat=26.12241234, lng=-80.13731234)
    assert await store.update(upd(position=raw))
    [found] = await store.nearby(Product.BHIVE, HERE, 1)
    assert (found.position.lat, found.position.lng) == (raw.lat, raw.lng)  # not GEO-quantized, not a cell center
    assert found.provider_id == "p1" and found.product is Product.BHIVE


async def test_older_and_equal_observations_rejected(store):
    t = fresh() - timedelta(seconds=5)
    assert await store.update(upd(observed_at=t))
    assert not await store.update(upd(observed_at=t))  # equal
    assert not await store.update(upd(observed_at=t - timedelta(seconds=1), position=Coordinates(lat=26.2, lng=-80.1)))
    [found] = await store.nearby(Product.BHIVE, HERE, 1)
    assert found.position == HERE  # the older update did not overwrite


async def test_observation_already_past_ttl_is_not_accepted(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=5, namespace=namespace)
    assert not await store.update(upd(observed_at=fresh() - timedelta(seconds=30)))
    assert await store.indexed_count(Product.BHIVE) == 0


async def test_identical_provider_id_in_both_products_is_isolated(store):
    far = Coordinates(lat=26.3, lng=-80.1)
    await store.update(upd(Product.BHIVE, "same-id", HERE))
    await store.update(upd(Product.RECON, "same-id", far))
    assert [p.position for p in await store.nearby(Product.BHIVE, HERE, 1)] == [HERE]
    assert await store.nearby(Product.RECON, HERE, 1) == []
    assert [p.position for p in await store.nearby(Product.RECON, far, 1)] == [far]
    assert await store.nearby(Product.BHIVE, far, 1) == []


async def test_keys_are_product_scoped(store, redis_client, namespace):
    await store.update(upd(Product.BHIVE, "k1"))
    await store.update(upd(Product.RECON, "k1"))
    keys = {k async for k in redis_client.scan_iter(match=f"{namespace}:*")}
    assert keys == {f"{namespace}:{{{p}}}:{suffix}" for p in ("BHIVE", "RECON") for suffix in ("geo", "exp", "p:k1")}


async def test_provider_movement_relocates_index(store):
    moved = Coordinates(lat=26.3, lng=-80.1)
    t = fresh() - timedelta(seconds=5)
    await store.update(upd(observed_at=t))
    await store.update(upd(position=moved, observed_at=t + timedelta(seconds=1)))
    assert await store.nearby(Product.BHIVE, HERE, 1) == []
    assert len(await store.nearby(Product.BHIVE, moved, 1)) == 1
    assert await store.indexed_count(Product.BHIVE) == 1  # moved, not duplicated


async def test_radius_boundary_and_exact_distance_filter(store):
    other = Coordinates(lat=26.1324, lng=-80.1373)
    await store.update(upd(position=other))
    exact = distance_km(HERE, other)
    assert len(await store.nearby(Product.BHIVE, HERE, exact)) == 1  # exactly on the boundary is inside
    assert len(await store.nearby(Product.BHIVE, HERE, exact * 1.001)) == 1
    assert await store.nearby(Product.BHIVE, HERE, exact * 0.9999) == []  # just outside is excluded


@pytest.mark.parametrize("lat0", [0.0, 26.0, 60.0, 80.0])
async def test_boundary_providers_are_never_lost_to_redis_distance_error(store, lat0):
    """Providers placed at exactly the radius (by the exact metric) from the centre, in many directions."""
    center = Coordinates(lat=lat0, lng=10.0)
    base = fresh() - timedelta(seconds=5)
    for n, bearing in enumerate(range(0, 360, 15)):
        dest = _destination(center.lat, center.lng, bearing, 5.0)
        got = Coordinates(lat=dest[0], lng=dest[1])
        radius = distance_km(center, got)  # the exact boundary for this provider
        await store.update(upd(provider=f"b{n}", position=got, observed_at=base + timedelta(milliseconds=n)))
        assert [p.provider_id for p in await store.nearby(Product.BHIVE, center, radius)] == [f"b{n}"], (lat0, bearing)
        await store.update(upd(provider=f"b{n}", position=Coordinates(lat=0, lng=-100),
                               observed_at=base + timedelta(seconds=1, milliseconds=n)))  # move away; keep index small


async def test_sub_millisecond_ordering_is_preserved(store):
    t = fresh() - timedelta(seconds=3)
    older, newer = t.replace(microsecond=100), t.replace(microsecond=900)
    far = Coordinates(lat=26.3, lng=-80.1)
    assert await store.update(upd(observed_at=older))
    assert await store.update(upd(observed_at=newer, position=far))  # 800 microseconds later: must win
    assert not await store.update(upd(observed_at=older))  # replay of the older one is rejected
    [found] = await store.nearby(Product.BHIVE, far, 1)
    assert found.observed_at == newer  # full microsecond precision round-trips


@pytest.mark.parametrize("radius", [0, -1, float("nan"), float("inf"), 101])
async def test_bad_radius_rejected(store, radius):
    with pytest.raises(ValueError):
        await store.nearby(Product.BHIVE, HERE, radius)


async def test_latitudes_beyond_redis_geo_limit_rejected(store):
    pole = Coordinates(lat=90, lng=0)
    with pytest.raises(UnsupportedLatitude):
        await store.update(upd(position=pole))
    with pytest.raises(UnsupportedLatitude):
        await store.nearby(Product.BHIVE, pole, 5)
    edge = Coordinates(lat=REDIS_GEO_MAX_LAT, lng=10)
    assert await store.update(upd(position=edge))


# -- TTL, ghost GEO members, cleanup -----------------------------------------------------------------------
async def test_expired_provider_hidden_and_ghost_member_pruned(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=1, namespace=namespace)
    await store.update(upd())
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
    await asyncio.sleep(1.3)
    # The hash expired, but Redis does NOT remove the GEO member: this is the ghost the assignment warns about.
    assert await store.indexed_count(Product.BHIVE) == 1
    assert await redis_client.exists(f"{namespace}:{{BHIVE}}:p:p1") == 0
    assert await store.nearby(Product.BHIVE, HERE, 1) == []  # never returned
    assert await store.indexed_count(Product.BHIVE) == 0  # and pruned by the query
    assert await redis_client.zcard(f"{namespace}:{{BHIVE}}:exp") == 0


async def test_cleanup_expired_is_bounded_and_isolated(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=1, namespace=namespace)
    for i in range(10):
        await store.update(upd(Product.BHIVE, f"b{i}"))
    await store.update(upd(Product.RECON, "r0"))
    await asyncio.sleep(1.3)
    assert await store.cleanup_expired(Product.BHIVE, limit=4) == 4
    assert await store.indexed_count(Product.BHIVE) == 6
    assert await store.cleanup_expired(Product.BHIVE, limit=100) == 6
    assert await store.indexed_count(Product.BHIVE) == 0
    assert await store.indexed_count(Product.RECON) == 1  # the other product was not touched
    with pytest.raises(ValueError):
        await store.cleanup_expired(Product.BHIVE, limit=0)


async def test_cleanup_never_removes_a_provider_that_heartbeated(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=2, namespace=namespace)
    assert await store.update(upd(observed_at=fresh()))
    await asyncio.sleep(1.2)
    assert await store.update(upd(observed_at=fresh()))  # heartbeat renews the expiry
    await asyncio.sleep(1.2)  # the first expiry (t+2s) has passed; the renewed one (t+3.2s) has not
    assert await store.cleanup_expired(Product.BHIVE) == 0
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
    await asyncio.sleep(2.2)  # now the renewed expiry has passed too
    assert await store.cleanup_expired(Product.BHIVE) == 1


async def test_prune_does_not_drop_a_member_whose_hash_exists(store, redis_client, namespace):
    await store.update(upd())
    assert await store._prune_ghosts(Product.BHIVE, ["p1"]) == 0
    await redis_client.delete(f"{namespace}:{{BHIVE}}:p:p1")  # hash lost, member remains
    assert await store._prune_ghosts(Product.BHIVE, ["p1"]) == 1
    assert await store.indexed_count(Product.BHIVE) == 0


async def test_old_observation_filtered_by_age_even_if_hash_alive(store):
    await store.update(upd(observed_at=fresh() - timedelta(seconds=10)))
    assert await store.nearby(Product.BHIVE, HERE, 1, now=fresh() + timedelta(seconds=120)) == []
    assert await store.nearby(Product.BHIVE, HERE, 1, now=fresh() - timedelta(seconds=30)) == []  # future obs


# -- concurrency -------------------------------------------------------------------------------------------
async def test_concurrent_out_of_order_writers_converge_on_newest(redis_client, namespace):
    stores = [RedisLocationStore(aioredis.from_url(REDIS_URL, decode_responses=True), ttl_seconds=60,
                                 namespace=namespace) for _ in range(4)]
    try:
        base = fresh() - timedelta(seconds=40)
        order = list(range(200))
        random.Random(5).shuffle(order)
        updates = [upd(provider="racer", observed_at=base + timedelta(milliseconds=i * 10),
                       position=Coordinates(lat=26.0 + i * 1e-5, lng=-80.2)) for i in order]
        results = await asyncio.gather(*(stores[n % 4].update(u) for n, u in enumerate(updates)))
        assert 1 <= sum(results) <= 200
        newest = max(updates, key=lambda u: u.observed_at)
        stored = await redis_client.hgetall(f"{namespace}:{{BHIVE}}:p:racer")
        assert int(stored["obs"]) == (newest.observed_at - datetime(1970, 1, 1, tzinfo=UTC)) // timedelta(microseconds=1)
        assert float(stored["lat"]) == newest.position.lat
        [found] = await stores[0].nearby(Product.BHIVE, newest.position, 1)
        assert found.position == newest.position
        assert await stores[0].indexed_count(Product.BHIVE) == 1
    finally:
        for s in stores:
            await s._r.aclose()


async def test_concurrent_duplicate_timestamp_accepts_exactly_one(store):
    t = fresh() - timedelta(seconds=2)
    results = await asyncio.gather(*(store.update(upd(observed_at=t, position=Coordinates(
        lat=26.0 + i * 1e-4, lng=-80.2))) for i in range(50)))
    assert sum(results) == 1


# -- failure and recovery ----------------------------------------------------------------------------------
async def test_flushed_redis_presents_no_online_providers_until_fresh_heartbeat(store, redis_client):
    await store.update(upd())
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
    keys = [k async for k in redis_client.scan_iter(match=f"{store.namespace}:*")]
    await redis_client.delete(*keys)  # simulates loss of all live state
    assert await store.nearby(Product.BHIVE, HERE, 1) == []
    assert await store.update(upd())  # a fresh heartbeat restores presence
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1


async def test_unreachable_redis_fails_closed():
    client = aioredis.from_url("redis://127.0.0.1:9/0", decode_responses=True, socket_connect_timeout=0.5)
    broken = RedisLocationStore(client, namespace="h4:test:unreachable")
    with pytest.raises(LocationStoreUnavailable):
        await broken.nearby(Product.BHIVE, HERE, 1)
    with pytest.raises(LocationStoreUnavailable):
        await broken.update(upd())
    await client.aclose()


async def test_missing_redis_url_has_no_silent_fallback(monkeypatch):
    monkeypatch.delenv("H4_REDIS_URL", raising=False)
    with pytest.raises(RuntimeError, match="H4_REDIS_URL"):
        RedisLocationStore.from_env()


@pytest.mark.parametrize("ttl", [0, -1, 3601])
def test_ttl_bounds(redis_client, ttl):
    with pytest.raises(ValueError):
        RedisLocationStore(redis_client, ttl_seconds=ttl)


@pytest.mark.skipif(shutil.which("docker") is None and not pgutil.require_services(), reason="docker not available")
async def test_real_container_restart_loses_state_then_recovers(store):
    """Restarts the actual Redis container (persistence is disabled in compose) and reconnects."""
    await store.update(upd())
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
    await asyncio.to_thread(
        subprocess.run, ["docker", "compose", "-f", str(ROOT / "docker" / "compose.dev.yml"), "restart", "redis"],
        check=True, capture_output=True, timeout=60)
    deadline, seen_down, result = time.monotonic() + 20, False, None
    while time.monotonic() < deadline:
        try:
            result = await store.nearby(Product.BHIVE, HERE, 1)
            break
        except LocationStoreUnavailable:
            seen_down = True  # failed closed while Redis was coming back
            await asyncio.sleep(0.3)
    assert result == []  # no provider presumed online after the restart
    assert await store.update(upd())  # script cache was flushed too; registered scripts reload on demand
    assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
    print(f"saw unavailable window: {seen_down}")


# -- simulation --------------------------------------------------------------------------------------------
async def test_100_provider_simulation_isolation_movement_and_parity(store):
    now = fresh()
    result = await run_simulation(store, now, per_product=50, steps=5)
    assert len(result.final_positions) == 100
    assert result.updates_attempted == 600 and result.updates_accepted == 600
    assert await store.indexed_count(Product.BHIVE) == 50 and await store.indexed_count(Product.RECON) == 50

    memory = MemoryLocationStore(ttl_seconds=60)
    await run_simulation(memory, now, per_product=50, steps=5)

    for product in (Product.BHIVE, Product.RECON):
        for radius in (3.0, 10.0, 25.0):
            expected = sorted(pid for (p, pid), pos in result.final_positions.items()
                              if p is product and distance_km(CENTER, pos) <= radius)
            got = await store.nearby(product, CENTER, radius, now=now)
            assert sorted(p.provider_id for p in got) == expected, (product, radius)
            assert all(p.product is product for p in got)
            parity = await memory.nearby(product, CENTER, radius, now=now)
            assert [p.provider_id for p in got] == [p.provider_id for p in parity]
            for a, b in zip(got, parity, strict=True):
                assert a.distance_km == pytest.approx(b.distance_km, abs=1e-9)
    # duplicate IDs: same 50 IDs in both products, different positions
    bhive = {p.provider_id: p.position for p in await store.nearby(Product.BHIVE, CENTER, 50, now=now)}
    recon = {p.provider_id: p.position for p in await store.nearby(Product.RECON, CENTER, 50, now=now)}
    assert set(bhive) == set(recon) == set(provider_ids(50))
    assert all(bhive[i] != recon[i] for i in bhive)


async def test_simulation_survives_expiry_and_restart_of_live_state(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=2, namespace=namespace)
    now = fresh()
    await run_simulation(store, now, per_product=50, steps=1)
    assert len(await store.nearby(Product.BHIVE, CENTER, 50, now=now)) == 50
    await asyncio.sleep(2.4)
    assert await store.nearby(Product.BHIVE, CENTER, 50) == []
    assert await store.nearby(Product.RECON, CENTER, 50) == []
    assert await store.indexed_count(Product.BHIVE) == 0 and await store.indexed_count(Product.RECON) == 0


# -- review follow-ups (silent-failure-hunter findings) ---------------------------------------------------------
async def test_apply_distinguishes_accepted_not_newer_and_expired(redis_client, namespace):
    from h4.location.store import UpdateOutcome

    store = RedisLocationStore(redis_client, ttl_seconds=5, namespace=namespace)
    t = fresh() - timedelta(seconds=1)
    assert await store.apply(upd(observed_at=t)) is UpdateOutcome.ACCEPTED
    assert await store.apply(upd(observed_at=t)) is UpdateOutcome.NOT_NEWER
    assert await store.apply(upd(observed_at=t - timedelta(seconds=1))) is UpdateOutcome.NOT_NEWER
    assert await store.apply(upd(provider="other", observed_at=fresh() - timedelta(seconds=30))) is UpdateOutcome.EXPIRED
    assert await store.update(upd(provider="third", observed_at=fresh())) is True


async def test_one_corrupt_record_does_not_break_the_query(store, redis_client, namespace, caplog):
    await store.update(upd(provider="good-1", position=HERE))
    await store.update(upd(provider="bad-obs", position=Coordinates(lat=26.1225, lng=-80.1373)))
    await store.update(upd(provider="bad-lat", position=Coordinates(lat=26.1226, lng=-80.1373)))
    await store.update(upd(provider="good-2", position=Coordinates(lat=26.1227, lng=-80.1373)))
    await redis_client.hset(f"{namespace}:{{BHIVE}}:p:bad-obs", "obs", "not-a-number")
    await redis_client.hset(f"{namespace}:{{BHIVE}}:p:bad-lat", "lat", "999.5")  # out of range: model rejects it
    found = await store.nearby(Product.BHIVE, HERE, 1)
    assert [p.provider_id for p in found] == ["good-1", "good-2"]  # the others still answered


async def test_corrupt_rows_are_logged_as_a_count_without_values(store, redis_client, namespace):
    import io
    import logging as _logging

    from h4.obs import JsonFormatter

    stream = io.StringIO()
    handler = _logging.StreamHandler(stream)
    handler.setFormatter(JsonFormatter())
    logger = _logging.getLogger("h4")
    logger.addHandler(handler)
    try:
        await store.update(upd(provider="bad", position=HERE))
        await redis_client.hset(f"{namespace}:{{BHIVE}}:p:bad", "lng", "nan-ish")
        assert await store.nearby(Product.BHIVE, HERE, 1) == []
    finally:
        logger.removeHandler(handler)
    assert '"event":"corrupt_live_rows"' in stream.getvalue() and '"count":1' in stream.getvalue()
    assert "nan-ish" not in stream.getvalue() and "26.1224" not in stream.getvalue()


async def test_prune_failure_does_not_discard_a_correct_answer(store, redis_client, namespace, monkeypatch):
    await store.update(upd(provider="live", position=HERE))
    await redis_client.zadd(f"{namespace}:{{BHIVE}}:geo", {"ghost": 0})  # a ghost GEO member: no hash
    await redis_client.geoadd(f"{namespace}:{{BHIVE}}:geo", (-80.1373, 26.1224, "ghost"))

    async def broken(*a, **k):
        raise LocationStoreUnavailable("prune failed")

    monkeypatch.setattr(store, "_prune_ghosts", broken)
    assert [p.provider_id for p in await store.nearby(Product.BHIVE, HERE, 1)] == ["live"]


async def test_truncation_is_reported(redis_client, namespace):
    store = RedisLocationStore(redis_client, ttl_seconds=60, namespace=namespace, max_results=2)
    for i in range(3):
        await store.update(upd(provider=f"t{i}", position=Coordinates(lat=26.1224 + i * 1e-4, lng=-80.1373)))
    result = await store.search(Product.BHIVE, HERE, 2)
    assert [p.provider_id for p in result.providers] == ["t0", "t1"] and result.truncated is True
    assert (await store.search(Product.BHIVE, Coordinates(lat=26.1224, lng=-80.1373), 0.001)).truncated is False


async def test_from_url_builds_a_working_store_and_from_env_delegates(monkeypatch, namespace):
    store = RedisLocationStore.from_url(REDIS_URL, namespace=namespace)
    try:
        assert await store.update(upd())
        assert len(await store.nearby(Product.BHIVE, HERE, 1)) == 1
        monkeypatch.setenv("H4_REDIS_URL", REDIS_URL)
        other = RedisLocationStore.from_env(namespace=namespace)
        assert len(await other.nearby(Product.BHIVE, HERE, 1)) == 1  # same data through a second client
        await other._r.aclose()
    finally:
        await store._r.aclose()


async def test_memory_store_matches_redis_on_latitude_limit_and_outcomes():
    """A store that works locally must not accept what Redis would reject."""
    from h4.location.store import MemoryLocationStore, UnsupportedLatitude, UpdateOutcome

    memory = MemoryLocationStore()
    with pytest.raises(UnsupportedLatitude):
        await memory.update(upd(position=Coordinates(lat=90, lng=0)))
    with pytest.raises(UnsupportedLatitude):
        await memory.nearby(Product.BHIVE, Coordinates(lat=-89, lng=0), 5)
    t = fresh()
    assert await memory.apply(upd(observed_at=t)) is UpdateOutcome.ACCEPTED
    assert await memory.apply(upd(observed_at=t)) is UpdateOutcome.NOT_NEWER
