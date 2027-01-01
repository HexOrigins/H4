"""H3 indexing helpers; cells are search hints, never roadside positions or routed ETAs.

Raw GPS coordinates stay authoritative. Cell centers are used only to size candidate searches.
Final radius and boundary decisions use exact distances (PostGIS in the database tier).
"""
import math

import h3

from h4.geo.config import configured_resolution, validate_resolution
from h4.geo.models import Coordinates

MAX_RADIUS_KM = 100.0
MAX_RINGS = 60
MAX_RING_ARG = 20
MAX_CHILD_DEPTH = 3


class RadiusTooLarge(ValueError):
    """The radius needs more rings than MAX_RINGS at this resolution; use a coarser one or scan exactly."""


def validate_radius_km(radius_km: float) -> float:
    if not math.isfinite(radius_km) or not 0 < radius_km <= MAX_RADIUS_KM:
        raise ValueError(f"radius_km must be finite and within (0, {MAX_RADIUS_KM}]")
    return float(radius_km)


def _valid_cell(cell: str) -> str:
    if not isinstance(cell, str) or not h3.is_valid_cell(cell):
        raise ValueError("invalid H3 cell")
    return cell


def cell_for(point: Coordinates, resolution: int | None = None) -> str:
    res = configured_resolution() if resolution is None else validate_resolution(resolution)
    return h3.latlng_to_cell(point.lat, point.lng, res)


def neighboring_cells(cell: str, rings: int = 1) -> set[str]:
    """The cell plus all cells within `rings` grid steps (a hexagon disk; pentagons have one fewer neighbor)."""
    if not 0 <= rings <= MAX_RING_ARG:
        raise ValueError(f"rings must be 0..{MAX_RING_ARG}")
    return set(h3.grid_disk(_valid_cell(cell), rings))


def parent_cell(cell: str, resolution: int) -> str:
    cell = _valid_cell(cell)
    if not 0 <= resolution <= h3.get_resolution(cell):
        raise ValueError("parent resolution must be between 0 and the cell resolution")
    return h3.cell_to_parent(cell, resolution)


def child_cells(cell: str, resolution: int) -> set[str]:
    cell = _valid_cell(cell)
    current = h3.get_resolution(cell)
    if not current <= resolution <= min(15, current + MAX_CHILD_DEPTH):
        raise ValueError(f"child resolution must be {current}..{min(15, current + MAX_CHILD_DEPTH)}")
    return set(h3.cell_to_children(cell, resolution))


def is_pentagon(cell: str) -> bool:
    return h3.is_pentagon(_valid_cell(cell))


def distance_km(a: Coordinates, b: Coordinates) -> float:
    """Spherical great-circle distance. Differs slightly from PostGIS spheroid distance (see geo contracts)."""
    return float(h3.great_circle_distance((a.lat, a.lng), (b.lat, b.lng), unit="km"))


def candidate_cells(point: Coordinates, radius_km: float, resolution: int | None = None) -> set[str]:
    """Cells that may contain a point within radius_km of `point`. A superset: callers must still
    filter by exact distance.

    A target within radius of the query point has its cell center within radius + 2R of the origin cell
    center (R = local cell circumradius), and a cell at grid distance k has its center at least
    k * s * sqrt(3)/2 away (s = local center spacing), so k = ceil((radius + 2R) / (s * sqrt(3)/2)) + 1 rings
    suffice. Verified by property tests across latitudes, not proven near pentagons.
    """
    radius_km = validate_radius_km(radius_km)
    origin = cell_for(point, resolution)
    center = h3.cell_to_latlng(origin)
    spacing = min(
        h3.great_circle_distance(center, h3.cell_to_latlng(n), unit="km") for n in h3.grid_ring(origin, 1)
    )
    circumradius = max(
        h3.great_circle_distance(center, vertex, unit="km") for vertex in h3.cell_to_boundary(origin)
    )
    rings = math.ceil((radius_km + 2 * circumradius) / (spacing * math.sqrt(3) / 2)) + 1
    if rings > MAX_RINGS:
        raise RadiusTooLarge(f"radius {radius_km} km needs {rings} rings (> {MAX_RINGS}) at this resolution")
    return set(h3.grid_disk(origin, rings))
