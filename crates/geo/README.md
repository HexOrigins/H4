# Geography

Use Point for validated latitude and longitude in degrees. It preserves the input
for precise geometry checks. LiveResolution defaults to 9 and accepts 5 through 11.
The caller supplies configuration and the trusted clock for ObservationPolicy.

H3O is under evaluation. The candidate disk uses the legacy spacing estimate.
It can miss untested cases. For a complete result use a full point scan or PostGIS.
A search exceeding 60 rings returns RadiusTooLarge. Never treat that as an empty
result. Use spherical distances for local radius checks and PostGIS for consequential
boundaries. Road travel requires routing.

Run `cargo test --locked -p h4-geo` for H3 C reference vectors, synthetic
boundary searches and observation thresholds.
