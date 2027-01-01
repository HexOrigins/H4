# Design decisions

Choices that affect people who use or build on H4. Items marked *planned* are decided but not implemented.

## Scope

- The nearby search only answers "who is nearby". The product assigns the job itself.
- One authentication system can serve several products. Membership, consent, position and visibility stay separate per
  product.
- *Planned:* a customer sees only their assigned provider, only during an active job.
- H4 returns no arrival times today. Road routing is needed before it can.

## Location and privacy

- Providers opt in and share only while on duty, including with an app in the background.
- *Planned:* an on-duty provider sends a position every 4 seconds
  ([the interval Uber's partner API documents](https://developer.uber.com/docs/guest-rides/references/api/webhooks/driver-location)).
- A live position expires after 60 seconds.
- No breadcrumb trail is stored.
- *Planned:* job events are kept 7 years, following the retention table in
  [Uber's driver privacy notice](https://www.uber.com/global/en/privacy-notice-drivers-delivery-people/), and people can
  ask for deletion except where law requires retention. The current maintenance function purges events older than the
  age it is given and nothing schedules it.
- Anyone operating H4 needs their own legal review of consent wording and retention before using real data.
- Service areas at the North or South Pole are not supported.

## Nearby search

- A product backend authenticates with its own key; the server stores only its SHA-256 digest.
- A point outside every market is a successful answer with its own `outcome`, distinct from "nobody nearby".
- If coverage, live state or authorization cannot be established, the answer is an error, never an empty list.
- Coverage is checked for the searched point only.
- Visibility is one database query per candidate. Large candidate sets will need batching.
- Ranking is by straight-line distance, then provider ID. A search older than 5 seconds is refused.
