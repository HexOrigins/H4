import math

import h3
import pytest
from pydantic import ValidationError

from h4.geo.config import (
    DEFAULT_RESOLUTION,
    H3_POLICY_VERSION,
    configured_resolution,
    validate_resolution,
)
from h4.geo.index import (
    MAX_RINGS,
    RadiusTooLarge,
    candidate_cells,
    cell_for,
    child_cells,
    distance_km,
    is_pentagon,
    neighboring_cells,
    parent_cell,
    validate_radius_km,
)
from h4.geo.models import Coordinates

FORT_LAUDERDALE = Coordinates(lat=26.1224, lng=-80.1373)


def test_default_resolution_and_policy_version():
    assert DEFAULT_RESOLUTION == 9 and H3_POLICY_VERSION.startswith("h3-v4")
    assert h3.get_resolution(cell_for(FORT_LAUDERDALE)) == 9


@pytest.mark.parametrize("raw", ["4", "12", "abc", "9.5"])
def test_env_resolution_invalid_fails_loudly(monkeypatch, raw):
    monkeypatch.setenv("H4_H3_RESOLUTION", raw)
    with pytest.raises(ValueError):
        configured_resolution()


def test_env_resolution_valid_and_unset(monkeypatch):
    monkeypatch.setenv("H4_H3_RESOLUTION", "8")
    assert configured_resolution() == 8
    monkeypatch.delenv("H4_H3_RESOLUTION")
    assert configured_resolution() == 9


@pytest.mark.parametrize("res", [-1, 0, 4, 12, 16])
def test_resolution_outside_live_band_rejected(res):
    with pytest.raises(ValueError):
        validate_resolution(res)


@pytest.mark.parametrize("res", [True, 9.0, "9"])
def test_resolution_wrong_type_rejected(res):
    with pytest.raises(TypeError):
        validate_resolution(res)


@pytest.mark.parametrize(("lat", "lng"), [(90, 0), (-90, 0), (90, 180), (-90, -180), (0, 180), (0, -180)])
def test_poles_and_antimeridian_produce_valid_cells(lat, lng):
    cell = cell_for(Coordinates(lat=lat, lng=lng))
    assert h3.is_valid_cell(cell)


def test_antimeridian_both_sides_are_same_or_adjacent():
    east = cell_for(Coordinates(lat=0, lng=179.9999))
    west = cell_for(Coordinates(lat=0, lng=-179.9999))
    assert west in neighboring_cells(east, 1)
    assert cell_for(Coordinates(lat=0, lng=180)) == cell_for(Coordinates(lat=0, lng=-180))


@pytest.mark.parametrize("bad", [float("nan"), float("inf"), -float("inf"), 91, -91])
def test_invalid_latitude_rejected(bad):
    with pytest.raises(ValidationError):
        Coordinates(lat=bad, lng=0)


@pytest.mark.parametrize("bad", [float("nan"), float("inf"), 181, -181])
def test_invalid_longitude_rejected(bad):
    with pytest.raises(ValidationError):
        Coordinates(lat=0, lng=bad)


def test_ring_sizes_hexagon_and_pentagon():
    hexagon = cell_for(FORT_LAUDERDALE)
    assert [len(neighboring_cells(hexagon, k)) for k in range(4)] == [1, 7, 19, 37]
    pentagon = h3.get_pentagons(9)[0]
    assert is_pentagon(pentagon) and not is_pentagon(hexagon)
    assert len(neighboring_cells(pentagon, 1)) == 6
    assert len(neighboring_cells(pentagon, 2)) == 16


@pytest.mark.parametrize("rings", [-1, 21])
def test_ring_bounds(rings):
    with pytest.raises(ValueError):
        neighboring_cells(cell_for(FORT_LAUDERDALE), rings)


@pytest.mark.parametrize("cell", ["", "zzz", "123", "8928308280fffff0"])
def test_invalid_cells_rejected(cell):
    with pytest.raises(ValueError):
        neighboring_cells(cell, 1)


def test_parent_and_children_roundtrip():
    cell = cell_for(FORT_LAUDERDALE)
    parent = parent_cell(cell, 7)
    assert h3.get_resolution(parent) == 7 and cell in child_cells(parent, 9)
    assert len(child_cells(cell, 10)) == 7
    with pytest.raises(ValueError):
        parent_cell(cell, 10)
    with pytest.raises(ValueError):
        child_cells(cell, 13)


@pytest.mark.parametrize("radius", [0, -1, float("nan"), float("inf"), 100.01])
def test_bad_radius_rejected(radius):
    with pytest.raises(ValueError):
        validate_radius_km(radius)
    with pytest.raises(ValueError):
        candidate_cells(FORT_LAUDERDALE, radius)


def test_radius_too_large_at_fine_resolution_is_explicit():
    with pytest.raises(RadiusTooLarge):
        candidate_cells(FORT_LAUDERDALE, 100, resolution=9)
    assert len(candidate_cells(FORT_LAUDERDALE, 100, resolution=6)) > 1
    assert MAX_RINGS == 60


def test_candidate_cells_include_origin_and_grow_with_radius():
    small = candidate_cells(FORT_LAUDERDALE, 0.5)
    big = candidate_cells(FORT_LAUDERDALE, 5)
    assert cell_for(FORT_LAUDERDALE) in small and small < big


def _destination(lat, lng, bearing_deg, dist_km):
    """Point at distance/bearing on the sphere (test helper, independent of H4 code)."""
    r = 6371.0088
    d, b = dist_km / r, math.radians(bearing_deg)
    p1, l1 = math.radians(lat), math.radians(lng)
    p2 = math.asin(math.sin(p1) * math.cos(d) + math.cos(p1) * math.sin(d) * math.cos(b))
    l2 = l1 + math.atan2(math.sin(b) * math.sin(d) * math.cos(p1), math.cos(d) - math.sin(p1) * math.sin(p2))
    return math.degrees(p2), (math.degrees(l2) + 540) % 360 - 180


ORIGINS = [
    (26.1224, -80.1373), (0.0, 0.0), (64.0, -21.9), (-54.8, -68.3), (84.0, 10.0), (-84.0, 100.0),
    (0.0, 179.99), (0.0, -179.99), (51.5, 0.0),
]


def _worst_case_origins(res):
    """Cell vertices nudged inward (the farthest a query point can be from its cell center) plus fixed origins."""
    origins = [Coordinates(lat=lat, lng=lng) for lat, lng in ORIGINS]
    for cell in (cell_for(Coordinates(lat=lat, lng=lng), res) for lat, lng in ORIGINS):
        clat, clng = h3.cell_to_latlng(cell)
        for vlat, vlng in h3.cell_to_boundary(cell):
            origins.append(Coordinates(lat=vlat + (clat - vlat) * 0.01, lng=vlng + (clng - vlng) * 0.01))
    pentagon = h3.get_pentagons(res)[0]
    plat, plng = h3.cell_to_latlng(pentagon)
    origins.append(Coordinates(lat=plat, lng=plng))
    for vlat, vlng in h3.cell_to_boundary(pentagon):
        origins.append(Coordinates(lat=vlat + (plat - vlat) * 0.01, lng=vlng + (plng - vlng) * 0.01))
    return origins


@pytest.mark.parametrize(("res", "radius"), [(9, 1.0), (9, 5.0), (8, 12.0), (7, 40.0), (10, 0.3)])
def test_candidates_cover_every_point_within_radius(res, radius):
    """Property test: no point inside the radius may fall outside the candidate set.

    Targets sit just inside the circle at every 3 degrees of bearing from worst-case query points
    (cell vertices, pentagons, high latitudes, antimeridian), the geometry that stresses ring sizing most.
    """
    for origin in _worst_case_origins(res):
        cells = candidate_cells(origin, radius, res)
        for bearing in range(0, 360, 3):
            tlat, tlng = _destination(origin.lat, origin.lng, bearing, radius * 0.999)
            target = Coordinates(lat=tlat, lng=tlng)
            assert distance_km(origin, target) <= radius
            assert cell_for(target, res) in cells, (res, radius, origin, bearing)


def test_distance_zero_and_symmetry():
    other = Coordinates(lat=26.2, lng=-80.1)
    assert distance_km(FORT_LAUDERDALE, FORT_LAUDERDALE) == 0
    assert distance_km(FORT_LAUDERDALE, other) == pytest.approx(distance_km(other, FORT_LAUDERDALE))
