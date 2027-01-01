# matching

Filters and ranks the candidates of one product. `rank` is a pure function: the
caller supplies the product, the time and the candidates, all from trusted server
context. It does not assign, dispatch, route, store or serve anything, and a
ranking reserves no capacity.

A ranking can be out of date: a provider whose authorization is revoked after the
search can still appear in it. Dispatch must re-check authorization before it
assigns.

Input is a `Snapshot`: the result of one availability search plus the time taken
just before that search. Map each `h4_adapters::LiveStore::nearby` provider to a
`Candidate`. Qualifications, prices and business rules stay in the product, which
passes only `Eligible`, `Ineligible` or `Unknown` for each candidate.

Rules:

- Only `Eligible` candidates with free capacity are ranked.
- Order is straight-line distance, then provider ID. Straight-line distance is not
  road distance or travel time. The result carries no distance.
- Excluded candidates get a reason and are listed in provider ID order.
- A search older than 5 seconds or from the future, a candidate of another
  product, a duplicate provider or an invalid distance refuses the whole snapshot.
- `truncated` is passed through. The live store keeps the 500 nearest providers
  before eligibility is applied, so a truncated result can miss eligible ones.

`Snapshot` does not carry the search result's `corrupt_rows`, so an empty ranking
can hide unreadable rows. The caller must log or alert on that count.

Freshness of each position is enforced by `LiveStore::nearby` (under 60 seconds at
search time). The search result does not carry observation times, so ranking does
not see or compare them.

Run `cargo test --locked -p h4-matching -- --include-ignored` with redis-server
on PATH. All data is synthetic.
