# H4 geo contracts (tested locally, not deployed)

H3 is an **index**: it groups and prunes. It is not a GPS provider, road router, ETA engine, customer pickup point or
price input. Raw coordinates, observation time and accuracy are always kept and returned as received; a cell center is
never substituted for a position (`test_nearby_returns_raw_gps_not_cell_center`).

## Inputs
| Contract | Rule | Where |
|---|---|---|
| Coordinates | finite, lat -90..90, lng -180..180; both 180 and -180 accepted (same cell) | `geo/models.py` |
| Timestamp | timezone-aware, normalised to UTC; naive rejected | `LocationUpdate` |
| Accuracy | model accepts 0..10000 m; **policy** rejects > 100 m for live availability | `geo/validation.py` |
| Age | stale if older than 60 s; future if more than 5 s ahead (clock skew) | `ObservationPolicy` |
| Radius | finite, > 0, <= 100 km | `validate_radius_km` |

Thresholds are policy defaults, not derived from field data, and are tunable per call via `ObservationPolicy`.
Rejections are typed (`stale`, `future`, `poor_accuracy`).

## H3 policy
- Library: h3-py 4.x (`latlng_to_cell`, `grid_disk`, `cell_to_parent`...). Policy id `h3-v4-res9-2026-10`.
- Resolution 9 (mean edge 0.2008 km) is an **initial hypothesis**. Configurable via `H4_H3_RESOLUTION`; the live band is
  5..11, and invalid values fail loudly (no silent fallback). Changing resolution requires re-indexing live state.
- `neighboring_cells(cell, k)`: grid disk, k 0..20 (hexagon 1, 7, 19, 37; pentagon 1, 6, 16). `parent_cell`, `child_cells`
  (up to 3 levels deeper), `is_pentagon` all validate cells.
- `candidate_cells(point, radius, res)`: a **superset** of cells that can hold a target within the radius, sized from the
  local cell spacing and circumradius, plus a one-ring margin. Measured to carry roughly two to three rings of slack. If more
  than 60 rings would be needed it raises `RadiusTooLarge`; `MemoryLocationStore` then scans exactly, per product.
  Property test: targets just inside the circle at every 3 degrees from cell vertices, a pentagon, high latitudes and the
  antimeridian are always in the set. Mutation check: cutting the ring count makes the test fail.

## Exactness
1. H3 prunes candidates. 2. Exact distance decides. In the database, `h4.distance_m` (WGS84 spheroid) and
`h4.markets_covering_point` are authoritative. The in-process filter uses H3's spherical great-circle distance, which differs
from PostGIS by up to **0.56 % measured** (sampled pairs up to ~100 km, latitudes 0..75). A provider within ~0.6 % of a radius
edge can therefore be classed differently by the two tiers; decisions that matter must use the database value.

## PostGIS semantics (verified on PostGIS 3.5.2)
- `markets_covering_point(product, lat, lng)` returns enabled markets of that product whose enabled area **covers** the point;
  boundaries and vertices count as covered. Out of every market -> no rows. Products never see each other's markets, even with
  identical market IDs. Invalid or NaN/Inf coordinates raise `22003`; NULL input returns no rows.
- **Geography edges are geodesics.** An edge between two points on the same parallel bulges poleward: in the tested square the
  north-edge midpoint is inside and the south-edge midpoint is outside. Densify edges (`ST_Segmentize`) or use meridian edges
  where exact parallel boundaries are required.
- Polygons crossing the antimeridian work as geography (both 180 and -180 covered). The migration's validity CHECK uses the
  planar geometry cast, which accepts these rings.
- Poles: lookups at +/-90 are valid and return no market unless one covers them; pole-to-pole distance is 20,003,931 m.
- **An area with a vertex on a pole covers that pole only for some longitudes.** `(90, 0)` is covered by the test wedge
  and `(90, 90)` is not, although both name the same point. Measured on PostGIS 3.5; the Rust adapter keeps this answer.
- A ring that circles a pole along one latitude fails the planar validity CHECK and cannot be stored.

## Not covered yet
Real routing ETA. This page describes the Python reference; see the crate READMEs for the Rust implementation.
