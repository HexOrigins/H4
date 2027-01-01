# Uber Engineering research: H3 spatial indexing

Source: https://www.uber.com/us/en/blog/h3/
Title: H3: Uber’s Hexagonal Hierarchical Spatial Index
Author: Isaac Brodsky; published 2018-06-27.
Saved for H4 research on 2026-10-19.

## Why it matters
Uber describes using hierarchical hexagonal cells to group geographic events, examine marketplace supply and demand, and support dispatch and pricing analysis. H3 is **a spatial index**; it is **not** a GPS provider, road routing engine, real-time communications service, or price calculator. The article explains that cells help approximate search neighborhoods while actual geographic points can differ from cell centroids.

## Implications for H4
- Use current H3 Python bindings and documentation, not outdated function names in this 2018 article.
- Validate coordinates, resolution 0..15, cell neighborhood behavior, pentagons, antimeridian, and proximity boundaries.
- Preserve original accurate GPS coordinates, timestamp, and accuracy: do not substitute the cell centroid for exact roadside pickup.
- Use cells for candidate discovery and supply/demand aggregation; use precise distance filtering and later route ETA for final decisions.
- Keep `BHIVE` and `RECON` scoped indexes separate.
- Treat H3 resolution 9 as an initial hypothesis, not a verified universal configuration.

## Additional authoritative references
- Current H3 docs: https://h3geo.org/docs/
- H3 Python binding quickstart: https://uber.github.io/h3-py/api_quick.html
- Redis GEOSEARCH: https://redis.io/docs/latest/commands/geosearch/
