"""PostGIS coverage and distance behaviour on a disposable local database (geodesic geography semantics)."""
import math
import random

import h3
import psycopg
import pytest
from pgutil import as_role

SQUARE = "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((-80.2 26.0,-80.0 26.0,-80.0 26.2,-80.2 26.2,-80.2 26.0)))')"
OTHER = "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((-81.0 25.0,-80.8 25.0,-80.8 25.2,-81.0 25.2,-81.0 25.0)))')"
ANTIMERIDIAN = "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((179 0,-179 0,-179 1,179 1,179 0)))')"


@pytest.fixture(scope="module")
def seeded(db_url):
    with psycopg.connect(db_url, autocommit=True) as conn:
        conn.execute("""
            insert into h4.geo_markets (product_id, id, name, timezone, enabled) values
              ('BHIVE','sfl','South Florida','America/New_York', true),
              ('RECON','sfl','South Florida (recon)','America/New_York', true),
              ('BHIVE','off','Disabled market','UTC', false),
              ('BHIVE','am','Antimeridian','Pacific/Fiji', true),
              ('BHIVE','dis-area','Disabled area','UTC', true)""")
        conn.execute(f"""
            insert into h4.geo_service_areas (product_id, market_id, area, enabled) values
              ('BHIVE','sfl',{SQUARE}, true),
              ('RECON','sfl',{OTHER}, true),
              ('BHIVE','off',ST_GeogFromText('SRID=4326;MULTIPOLYGON(((10 10,11 10,11 11,10 11,10 10)))'), true),
              ('BHIVE','am',{ANTIMERIDIAN}, true),
              ('BHIVE','dis-area',ST_GeogFromText('SRID=4326;MULTIPOLYGON(((20 20,21 20,21 21,20 21,20 20)))'), false)""")
    return db_url


def covering(url, product, lat, lng):
    with psycopg.connect(url) as conn:
        return [r[0] for r in conn.execute("select * from h4.markets_covering_point(%s,%s,%s)", (product, lat, lng))]


@pytest.mark.parametrize(("label", "lat", "lng", "expected"), [
    ("inside", 26.1, -80.1, ["sfl"]),
    ("west meridian edge (exact boundary)", 26.1, -80.2, ["sfl"]),
    ("east meridian edge (exact boundary)", 26.1, -80.0, ["sfl"]),
    ("vertex", 26.0, -80.2, ["sfl"]),
    ("just outside the west edge", 26.1, -80.2000001, []),
    ("far outside any market", 27.0, -80.0, []),
    ("north pole", 90.0, 0.0, []),
    ("south pole", -90.0, 0.0, []),
    ("inside the area disabled by flag", 20.5, 20.5, []),
    ("inside a disabled market", 10.5, 10.5, []),
])
def test_boundary_and_out_of_market(seeded, label, lat, lng, expected):
    assert covering(seeded, "BHIVE", lat, lng) == expected, label


def test_geodesic_edges_not_parallels(seeded):
    """Documented behaviour: edges are great-circle arcs. The north-edge midpoint is inside the polygon and the
    south-edge midpoint is outside, even though both lie on the 'boundary' latitudes. Densify edges
    (ST_Segmentize) or use meridian boundaries when exact parallel edges matter."""
    assert covering(seeded, "BHIVE", 26.2, -80.1) == ["sfl"]
    assert covering(seeded, "BHIVE", 26.0, -80.1) == []


def test_antimeridian_polygon_covers_both_sides_only(seeded):
    for lng in (179.5, 180.0, -180.0, -179.5):
        assert covering(seeded, "BHIVE", 0.5, lng) == ["am"], lng
    for lng in (0.0, 90.0, -90.0):
        assert covering(seeded, "BHIVE", 0.5, lng) == []


def test_same_market_id_resolves_per_product(seeded):
    assert covering(seeded, "BHIVE", 26.1, -80.1) == ["sfl"]
    assert covering(seeded, "RECON", 26.1, -80.1) == []
    assert covering(seeded, "RECON", 25.1, -80.9) == ["sfl"]
    assert covering(seeded, "BHIVE", 25.1, -80.9) == []
    assert covering(seeded, "UNKNOWN", 26.1, -80.1) == []


@pytest.mark.parametrize(("lat", "lng"), [(91, 0), (-91, 0), (0, 181), (0, -181),
                                          (float("nan"), 0), (0, float("nan")), (float("inf"), 0)])
def test_invalid_coordinates_raise(seeded, lat, lng):
    with psycopg.connect(seeded) as conn, pytest.raises(psycopg.errors.NumericValueOutOfRange):
        conn.execute("select * from h4.markets_covering_point('BHIVE', %s, %s)", (lat, lng))


def test_null_arguments_return_no_rows(seeded):
    with psycopg.connect(seeded) as conn:
        assert conn.execute("select * from h4.markets_covering_point('BHIVE', null, 0)").fetchall() == []
        assert conn.execute("select h4.distance_m(null, 0, 0, 0)").fetchone()[0] is None


def test_distance_special_cases(seeded):
    with psycopg.connect(seeded) as conn:
        def d(*a):
            return conn.execute("select h4.distance_m(%s,%s,%s,%s)", a).fetchone()[0]
        assert d(26.1, -80.1, 26.1, -80.1) == 0
        assert d(90, 0, 90, 180) == pytest.approx(0, abs=1e-6)  # same point: the pole
        assert d(0, 179.9, 0, -179.9) == pytest.approx(22264, rel=0.01)  # across the antimeridian, not 40,000 km
        assert d(90, 0, -90, 0) == pytest.approx(20003931, rel=1e-4)
        assert d(26.1224, -80.1373, 25.7617, -80.1918) == pytest.approx(d(25.7617, -80.1918, 26.1224, -80.1373))


def test_distance_rejects_bad_input(seeded):
    with psycopg.connect(seeded) as conn, pytest.raises(psycopg.errors.NumericValueOutOfRange):
        conn.execute("select h4.distance_m(91, 0, 0, 0)")


def test_application_spherical_distance_close_to_postgis_spheroid(seeded):
    """Bounds the pruning-radius vs final-answer discrepancy: H3's sphere versus PostGIS's spheroid."""
    rng = random.Random(42)
    worst = 0.0
    with psycopg.connect(seeded) as conn:
        for _ in range(300):
            lat1, lng1 = rng.uniform(-80, 80), rng.uniform(-179, 179)
            lat2, lng2 = lat1 + rng.uniform(-0.9, 0.9), lng1 + rng.uniform(-0.9, 0.9)
            lng2 = max(-180, min(180, lng2))
            exact = conn.execute("select h4.distance_m(%s,%s,%s,%s)", (lat1, lng1, lat2, lng2)).fetchone()[0]
            sphere = h3.great_circle_distance((lat1, lng1), (lat2, lng2), unit="m")
            if exact > 1000:
                worst = max(worst, abs(sphere - exact) / exact)
    assert worst < 0.006, worst
    assert math.isfinite(worst)


@pytest.mark.parametrize("role", ["anon", "authenticated", "bhive_backend", "recon_backend", "h4_maintenance"])
def test_query_functions_denied_to_other_roles(seeded, role):
    _, err = as_role(seeded, role, "select * from h4.markets_covering_point('BHIVE', 26.1, -80.1)")
    assert err == "InsufficientPrivilege"
    _, err = as_role(seeded, role, "select h4.distance_m(0, 0, 1, 1)")
    assert err == "InsufficientPrivilege"


@pytest.mark.parametrize(("role", "product", "expected"), [
    ("h4_bhive_runtime", "BHIVE", [("sfl",)]),
    ("h4_bhive_runtime", "RECON", []),  # RLS: a runtime role cannot resolve another product's markets
    ("h4_recon_runtime", "BHIVE", []),
    ("h4_recon_runtime", "RECON", []),  # RECON's 'sfl' area is elsewhere, so this BHIVE point is outside it
])
def test_query_functions_are_product_scoped_for_runtime_roles(seeded, role, product, expected):
    rows, err = as_role(seeded, role, f"select * from h4.markets_covering_point('{product}', 26.1, -80.1)")
    assert err is None and rows == expected
    rows, err = as_role(seeded, role, "select h4.distance_m(0, 0, 0, 1)")
    assert err is None and rows[0][0] == pytest.approx(111319, rel=0.001)


def test_recon_runtime_resolves_only_its_own_market(seeded):
    rows, err = as_role(seeded, "h4_recon_runtime", "select * from h4.markets_covering_point('RECON', 25.1, -80.9)")
    assert err is None and rows == [("sfl",)]
    rows, err = as_role(seeded, "h4_bhive_runtime", "select * from h4.markets_covering_point('RECON', 25.1, -80.9)")
    assert err is None and rows == []


def test_api_roles_hold_no_direct_function_grants(seeded):
    with psycopg.connect(seeded) as conn:
        for role in ("anon", "authenticated"):
            for fn in ("h4.markets_covering_point(text, double precision, double precision)",
                       "h4.distance_m(double precision, double precision, double precision, double precision)"):
                assert not conn.execute("select has_function_privilege(%s, %s, 'execute')", (role, fn)).fetchone()[0]
