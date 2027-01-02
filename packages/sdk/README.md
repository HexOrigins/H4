# sdk

Typed client for the H4 API. It adds no business rules and has two calls: location ingestion and, for product
backends, who is nearby.
It is not on a package registry. From v0.3.0, releases attach a tarball that holds the client and its types:

```sh
npm install https://github.com/HexOrigins/H4/releases/download/v0.3.0/h4-sdk-0.3.0.tgz
```

Maintainers build it with `node scripts/pack-sdk.mjs <version>`, which writes it to `dist/`.

```ts
import { sendLocation } from "@h4/sdk";

const result = await sendLocation({
  baseUrl, // https only
  product: "bhive",
  token, // the signed-in user's access token
  location: { lat, lng, accuracy_m, observed_at: new Date().toISOString() },
});
if (result.ok)
  result.accepted; // false: duplicate or older, nothing changed
else result.error; // "forbidden", "throttled", ... with result.requestId for support
```

Send only those four location fields; the server refuses any other. Every contract status resolves. The
call rejects on a network failure, a timeout (10 seconds unless you pass `signal`), a redirect, or an answer the contract
does not describe (`UnexpectedResponseError`). It does not retry. Wait `retryAfterSeconds` after `throttled`.

## How often to report

A provider on duty must send a position **at least every 30 seconds**; positions expire after 60. Send one every few
seconds (4 is planned for the pilot), and add a little random delay so many phones do not report at the same instant. A server
answers 429 above one update a second per provider. After a rejected call or `unavailable`, send the newest position
next time instead of queueing old ones. While the live store is warming up after a restart, searches answer
`unavailable` for up to a minute.

## From a product backend

```ts
import { findNearbyProviders } from "@h4/sdk";

const result = await findNearbyProviders({
  baseUrl, // https only
  product: "bhive",
  key, // this product's backend key; never ship it to a browser or an app
  query: { lat, lng, radius_m: 5000, limit: 20 },
});
if (!result.ok)
  result.error; // "unavailable", "unauthorized", ...: not the same as nobody nearby
else if (result.outcome === "outside_coverage") {
  // The point is in none of the product's markets.
} else result.providers; // closest first; filter for qualifications and assign the job yourself
```

It rejects the same way `sendLocation` does, and its errors never quote the key.
