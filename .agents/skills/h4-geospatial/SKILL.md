---
name: h4-geospatial
description: Implement or review Rust geographic indexing, coverage, H3O parity and distance.
---
# h4-geospatial

Validate input units, finite bounds, accuracy, timestamp and resolution policy. Compare H3O against authoritative H3 test vectors and prior tests, including antimeridian, poles, pentagon neighbors and cross-resolution containment. H3 filters candidates; exact coordinate/PostGIS checks decide service eligibility, and route adapters estimate roads. Never use cell center as precise pickup or grid steps as ETA. Use synthetic data; require deterministic regressions, property tests and bounded performance checks.
