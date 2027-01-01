"""Live position store contracts and a deterministic in-memory implementation."""
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta
from enum import StrEnum
from typing import Protocol

from h4.geo.config import configured_resolution, validate_resolution
from h4.geo.index import RadiusTooLarge, candidate_cells, cell_for, distance_km, validate_radius_km
from h4.geo.models import Coordinates, LocationUpdate, NearbyProvider, Product

# Redis GEO cannot index beyond the Web Mercator latitude limit. Every store enforces it so a store that works
# locally (memory) cannot accept data the production store (Redis) would reject.
REDIS_GEO_MAX_LAT = 85.05112878
DEFAULT_MAX_RESULTS = 500


class UnsupportedLatitude(ValueError):
    """Latitude outside what the live index can hold (+/-85.05112878)."""


def check_latitude(lat: float) -> None:
    if abs(lat) > REDIS_GEO_MAX_LAT:
        raise UnsupportedLatitude(f"latitude must be within +/-{REDIS_GEO_MAX_LAT} for the live index")


class UpdateOutcome(StrEnum):
    ACCEPTED = "accepted"
    NOT_NEWER = "not_newer"  # equal or older than the stored observation (replay / out of order)
    EXPIRED = "expired"  # already older than the store's TTL, so it would never be visible


@dataclass(frozen=True)
class NearbyResult:
    providers: list[NearbyProvider]
    truncated: bool = False  # True when more matches existed than max_results


class LiveLocationStore(Protocol):
    async def apply(self, location: LocationUpdate) -> UpdateOutcome: ...
    async def update(self, location: LocationUpdate) -> bool: ...
    async def search(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> NearbyResult: ...
    async def nearby(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> list[NearbyProvider]: ...


class MemoryLocationStore:
    """Simulation only: not concurrency-safe across processes, no cleanup of expired entries.

    Freshness is evaluated at query time against an injectable `now` (deterministic tests), so `apply` never
    returns EXPIRED; the Redis store, which has a real TTL, does.
    """

    def __init__(self, ttl_seconds: int = 60, resolution: int | None = None,
                 max_results: int = DEFAULT_MAX_RESULTS):
        if ttl_seconds <= 0:
            raise ValueError("ttl must be positive")
        if max_results < 1:
            raise ValueError("max_results must be positive")
        self.ttl = timedelta(seconds=ttl_seconds)
        self.resolution = configured_resolution() if resolution is None else validate_resolution(resolution)
        self.max_results = max_results
        self._locations: dict[tuple[Product, str], LocationUpdate] = {}
        self._cells: dict[tuple[Product, str], str] = {}
        self._by_cell: dict[tuple[Product, str], set[str]] = {}

    async def apply(self, location: LocationUpdate) -> UpdateOutcome:
        check_latitude(location.position.lat)
        key = (location.product, location.provider_id)
        previous = self._locations.get(key)
        if previous and location.observed_at <= previous.observed_at:
            return UpdateOutcome.NOT_NEWER
        old_cell = self._cells.get(key)
        new_cell = cell_for(location.position, self.resolution)
        if old_cell is not None and old_cell != new_cell:
            members = self._by_cell[(location.product, old_cell)]
            members.discard(location.provider_id)
            if not members:
                del self._by_cell[(location.product, old_cell)]
        self._locations[key] = location
        self._cells[key] = new_cell
        self._by_cell.setdefault((location.product, new_cell), set()).add(location.provider_id)
        return UpdateOutcome.ACCEPTED

    async def update(self, location: LocationUpdate) -> bool:
        return await self.apply(location) is UpdateOutcome.ACCEPTED

    def _candidates(self, product: Product, point: Coordinates, radius_km: float) -> list[str]:
        try:
            cells = candidate_cells(point, radius_km, self.resolution)
        except RadiusTooLarge:  # exact scan of this product only
            return [provider for (p, provider) in self._locations if p == product]
        found: list[str] = []
        for cell in cells:
            found.extend(self._by_cell.get((product, cell), ()))
        return found

    async def search(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> NearbyResult:
        validate_radius_km(radius_km)
        check_latitude(point.lat)
        now = now or datetime.now(UTC)
        matches = []
        for provider_id in self._candidates(product, point, radius_km):
            location = self._locations[(product, provider_id)]
            if location.observed_at > now or now - location.observed_at > self.ttl:
                continue
            distance = distance_km(point, location.position)  # exact filter after H3 pruning
            if distance <= radius_km:
                matches.append(NearbyProvider(provider_id=provider_id, product=product,
                    position=location.position, observed_at=location.observed_at,
                    distance_km=distance))
        matches.sort(key=lambda provider: (provider.distance_km, provider.provider_id))
        return NearbyResult(matches[: self.max_results], truncated=len(matches) > self.max_results)

    async def nearby(self, product: Product, point: Coordinates, radius_km: float,
                     now: datetime | None = None) -> list[NearbyProvider]:
        return (await self.search(product, point, radius_km, now)).providers
