# contracts

The canonical, versioned definition of the H4 API: request, success and error bodies, statuses, headers, paths and
limits. `apps/server` uses these types, and [`packages/contracts`](../../packages/contracts) is generated from them.

After a change, run `H4_WRITE_CONTRACT=1 cargo test -p h4-contracts` and commit the result. A plain `cargo test` fails
while the generated file is stale. Two versioned API routes exist today: `POST /v1/{bhive,recon}/locations`
and `POST /v1/{bhive,recon}/providers/nearby`. The server's `/healthz` and `/readyz` are operational and outside this
contract.
