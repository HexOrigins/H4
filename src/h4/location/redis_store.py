"""Redis-backed LiveLocationStore: ephemeral, product-scoped live provider positions.

Redis is a cache of *current* positions, never durable or financial truth. Everything here is rebuildable:
after a restart or flush no provider is presumed online until a fresh heartbeat arrives.

Per product (`{ns}:{PRODUCT}:...`, the braces are a cluster hash tag so one product's keys share a slot):
  geo   sorted set (GEOADD)      provider position index, used only to discover candidates
  p:<id> hash, PEXPIRE ttl       raw lat/lng, observed ms, accuracy, H3 cell, server heartbeat ms
  exp   sorted set               provider -> expiry ms, so stale GEO members can be removed in bounded batches

A hash TTL does NOT remove the GEO member, so queries verify every hit against its hash and prune ghosts.
"""
import logging
import os
from collections.abc import Awaitable
from datetime import UTC, datetime, timedelta
from typing import Any, TypeVar

import redis.asyncio as aioredis
from pydantic import ValidationError
from redis.exceptions import ConnectionError as RedisConnectionError
from redis.exceptions import TimeoutError as RedisTimeoutError

from h4.geo.config import configured_resolution, validate_resolution
from h4.geo.index import cell_for, distance_km, validate_radius_km
from h4.geo.models import Coordinates, LocationUpdate, NearbyProvider, Product
from h4.location.store import (
    DEFAULT_MAX_RESULTS,
    REDIS_GEO_MAX_LAT,
    NearbyResult,
    UnsupportedLatitude,
    UpdateOutcome,
    check_latitude,
)
from h4.obs import log_event

__all__ = ["REDIS_GEO_MAX_LAT", "LocationStoreUnavailable", "RedisLocationStore", "UnsupportedLatitude"]

log = logging.getLogger("h4.location.redis")
MAX_TTL_SECONDS = 3600
T = TypeVar("T")


_EPOCH = datetime(1970, 1, 1, tzinfo=UTC)
_ONE_US = timedelta(microseconds=1)
# Redis computes GEOSEARCH distances on its own 52-bit geohash grid and Earth radius (documented error up to ~0.5%).
# Candidates are fetched with a widened radius, then the exact filter decides.
GEOSEARCH_RADIUS_MARGIN = 0.01
GEOSEARCH_RADIUS_PAD_KM = 0.05


def _epoch_us(moment: datetime) -> int:
    return (moment - _EPOCH) // _ONE_US


class LocationStoreUnavailable(RuntimeError):
    """Redis cannot be reached. Callers must treat this as 'no providers known', never as 'all online'."""


# Atomic compare-and-update. Returns 1 accepted, 0 not newer than the stored observation, -1 already expired.
# Observation times are integer MICROseconds since the epoch (datetime precision), so sub-millisecond ordering is exact
# and still below 2^53, the limit of Lua's doubles. Redis TIME (not the client clock) stamps the heartbeat and expiry.
_UPDATE = """
local t = redis.call('TIME')
local now_us = t[1] * 1000000 + t[2]
local now_ms = math.floor(now_us / 1000)
local obs = tonumber(ARGV[2])
local ttl = tonumber(ARGV[7])
if obs < now_us - ttl * 1000 then return -1 end
local prev = redis.call('HGET', KEYS[1], 'obs')
if prev and tonumber(prev) >= obs then return 0 end
redis.call('HSET', KEYS[1], 'lat', ARGV[3], 'lng', ARGV[4], 'acc', ARGV[5], 'cell', ARGV[6],
           'obs', ARGV[2], 'hb', now_ms)
redis.call('PEXPIRE', KEYS[1], ttl)
redis.call('GEOADD', KEYS[2], ARGV[4], ARGV[3], ARGV[1])
redis.call('ZADD', KEYS[3], now_ms + ttl, ARGV[1])
return 1
"""

# Removes GEO members whose expiry has passed, at most ARGV[1] per call. Atomic with updates, so a provider
# that heartbeated (new expiry score) is never removed.
_CLEANUP = """
local t = redis.call('TIME')
local now_ms = t[1] * 1000 + math.floor(t[2] / 1000)
local ids = redis.call('ZRANGEBYSCORE', KEYS[2], '-inf', now_ms, 'LIMIT', 0, tonumber(ARGV[1]))
for _, id in ipairs(ids) do
  redis.call('ZREM', KEYS[1], id)
  redis.call('ZREM', KEYS[2], id)
end
return #ids
"""

# Removes GEO members whose provider hash no longer exists. KEYS = geo, exp, then one hash key per id in ARGV.
# The existence check and removal are one atomic step, so a concurrently updated provider is never dropped.
_PRUNE = """
local removed = 0
for i = 1, #ARGV do
  if redis.call('EXISTS', KEYS[i + 2]) == 0 then
    redis.call('ZREM', KEYS[1], ARGV[i])
    redis.call('ZREM', KEYS[2], ARGV[i])
    removed = removed + 1
  end
end
return removed
"""


class RedisLocationStore:
    def __init__(self, client: aioredis.Redis, ttl_seconds: int = 60, namespace: str = "h4:live",
                 resolution: int | None = None, max_results: int = DEFAULT_MAX_RESULTS):
        if not 1 <= ttl_seconds <= MAX_TTL_SECONDS:
            raise ValueError(f"ttl_seconds must be 1..{MAX_TTL_SECONDS}")
        if max_results < 1:
            raise ValueError("max_results must be positive")
        self._r = client
        self.ttl = timedelta(seconds=ttl_seconds)
        self.namespace = namespace
        self.resolution = configured_resolution() if resolution is None else validate_resolution(resolution)
        self.max_results = max_results
        self._update = client.register_script(_UPDATE)
        self._cleanup = client.register_script(_CLEANUP)
        self._prune = client.register_script(_PRUNE)

    @classmethod
    def from_url(cls, url: str, **kwargs: Any) -> "RedisLocationStore":
        client = aioredis.from_url(url, decode_responses=True, socket_timeout=2, socket_connect_timeout=2)
        return cls(client, **kwargs)

    @classmethod
    def from_env(cls, **kwargs: Any) -> "RedisLocationStore":
        """Build from H4_REDIS_URL. A missing URL is an error: there is no silent in-memory fallback."""
        url = os.getenv("H4_REDIS_URL")
        if not url:
            raise RuntimeError("H4_REDIS_URL is not set; refusing to fall back to an in-memory store")
        return cls.from_url(url, **kwargs)

    # -- keys ---------------------------------------------------------------------------------------------
    def _geo(self, product: Product) -> str:
        return f"{self.namespace}:{{{product.value}}}:geo"

    def _exp(self, product: Product) -> str:
        return f"{self.namespace}:{{{product.value}}}:exp"

    def _hash(self, product: Product, provider_id: str) -> str:
        return f"{self.namespace}:{{{product.value}}}:p:{provider_id}"

    @staticmethod
    async def _guard(awaitable: Awaitable[T]) -> T:
        try:
            return await awaitable
        except (RedisConnectionError, RedisTimeoutError, OSError) as exc:
            raise LocationStoreUnavailable("live location store unavailable") from exc

    # -- LiveLocationStore ----------------------------------------------------------------------------------
    async def apply(self, location: LocationUpdate) -> UpdateOutcome:
        check_latitude(location.position.lat)
        product, provider = location.product, location.provider_id
        result = int(await self._guard(self._update(
            keys=[self._hash(product, provider), self._geo(product), self._exp(product)],
            args=[provider, _epoch_us(location.observed_at), repr(location.position.lat),
                  repr(location.position.lng), repr(location.accuracy_m),
                  cell_for(location.position, self.resolution), int(self.ttl.total_seconds() * 1000)],
        )))
        return {1: UpdateOutcome.ACCEPTED, 0: UpdateOutcome.NOT_NEWER, -1: UpdateOutcome.EXPIRED}[result]

    async def update(self, location: LocationUpdate) -> bool:
        return await self.apply(location) is UpdateOutcome.ACCEPTED

    async def search(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> NearbyResult:
        validate_radius_km(radius_km)
        check_latitude(point.lat)
        now = now or datetime.now(UTC)
        hits: list[str] = await self._guard(self._r.geosearch(  # type: ignore[arg-type]
            self._geo(product), longitude=point.lng, latitude=point.lat,
            radius=radius_km * (1 + GEOSEARCH_RADIUS_MARGIN) + GEOSEARCH_RADIUS_PAD_KM, unit="km", sort="ASC"))
        if not hits:
            return NearbyResult([])
        pipe = self._r.pipeline(transaction=False)
        for provider_id in hits:
            pipe.hmget(self._hash(product, provider_id), ["lat", "lng", "obs"])
        rows = await self._guard(pipe.execute())

        matches: list[NearbyProvider] = []
        ghosts: list[str] = []
        corrupt = 0
        for provider_id, (lat, lng, obs) in zip(hits, rows, strict=True):
            if lat is None or lng is None or obs is None:
                ghosts.append(provider_id)  # GEO member without a live hash: expired or lost
                continue
            try:
                observed_at = _EPOCH + timedelta(microseconds=int(obs))
                position = Coordinates(lat=float(lat), lng=float(lng))  # raw GPS from the hash, not GEO-quantized
            except (ValueError, OverflowError, ValidationError):
                corrupt += 1  # one bad record must not take down every query; it is skipped and counted
                continue
            if observed_at > now or now - observed_at > self.ttl:
                continue
            distance = distance_km(point, position)  # exact filter after Redis candidate discovery
            if distance <= radius_km:
                matches.append(NearbyProvider(provider_id=provider_id, product=product, position=position,
                                              observed_at=observed_at, distance_km=distance))
        if corrupt:
            log_event(log, logging.ERROR, "corrupt_live_rows", product=product.value, count=corrupt)
        if ghosts:
            try:
                await self._prune_ghosts(product, ghosts)
            except LocationStoreUnavailable:  # the answer is already correct; cleanup can wait for the next call
                log_event(log, logging.WARNING, "prune_failed", product=product.value, count=len(ghosts))
        matches.sort(key=lambda m: (m.distance_km, m.provider_id))
        return NearbyResult(matches[: self.max_results], truncated=len(matches) > self.max_results)

    async def nearby(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> list[NearbyProvider]:
        return (await self.search(product, point, radius_km, now)).providers

    # -- maintenance ----------------------------------------------------------------------------------------
    async def _prune_ghosts(self, product: Product, ids: list[str]) -> int:
        keys = [self._geo(product), self._exp(product), *(self._hash(product, i) for i in ids)]
        return int(await self._guard(self._prune(keys=keys, args=ids)))

    async def cleanup_expired(self, product: Product, limit: int = 1000) -> int:
        """Remove up to `limit` expired GEO members for one product. Safe to call repeatedly (e.g. a worker)."""
        if limit < 1:
            raise ValueError("limit must be positive")
        return int(await self._guard(self._cleanup(keys=[self._geo(product), self._exp(product)], args=[limit])))

    async def indexed_count(self, product: Product) -> int:
        """Number of GEO members for the product, including ghosts not yet cleaned (observability/tests)."""
        return int(await self._guard(self._r.zcard(self._geo(product))))  # type: ignore[arg-type]
