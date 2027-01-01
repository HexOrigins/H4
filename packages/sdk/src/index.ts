import {
  AUTHORIZATION_PREFIX,
  CONTENT_TYPE,
  LOCATION_ERRORS,
  LOCATION_PATHS,
  MAX_PRODUCT_KEY_BYTES,
  MIN_PRODUCT_KEY_BYTES,
  NEARBY_ERRORS,
  NEARBY_PATHS,
} from "@h4/contracts";
import type {
  LocationErrorCode,
  LocationErrorStatus,
  LocationProduct,
  LocationRequest,
  NearbyErrorCode,
  NearbyErrorStatus,
  NearbyRequest,
  NearbyResponse,
} from "@h4/contracts";

export type {
  LocationErrorCode,
  LocationErrorStatus,
  LocationProduct,
  LocationRequest,
  NearbyErrorCode,
  NearbyErrorStatus,
  NearbyRequest,
};

export type SendLocationOptions = {
  /** The H4 origin. It must be HTTPS. */
  baseUrl: string;
  product: LocationProduct;
  /** The signed-in user's access token. It is sent once and never stored. */
  token: string;
  location: LocationRequest;
  /** Replaces the default 10 second timeout. */
  signal?: AbortSignal;
  fetch?: typeof fetch;
};

export type SendLocationResult =
  | { ok: true; accepted: boolean; requestId: string }
  | {
      ok: false;
      status: LocationErrorStatus;
      error: LocationErrorCode;
      requestId: string;
      /** Present on `throttled`. */
      retryAfterSeconds?: number;
    };

/** The answer was not one the contract describes, so nothing is known about the outcome. */
export class UnexpectedResponseError extends Error {
  readonly status: number;
  constructor(status: number) {
    super(`unexpected response from H4 (HTTP ${status})`);
    this.name = "UnexpectedResponseError";
    this.status = status;
  }
}

const isErrorStatus = (status: number): status is LocationErrorStatus =>
  Object.hasOwn(LOCATION_ERRORS, status);

type Call = {
  baseUrl: string;
  path: string;
  credential: string;
  body: string;
  signal?: AbortSignal | undefined;
  fetch?: typeof fetch | undefined;
};

/** One POST. No error it throws quotes the credential. */
async function post(call: Call) {
  // A product outside the contract has no path, and "undefined" would change the host.
  if (typeof call.path !== "string") throw new TypeError("unknown product");
  const url = new URL(call.baseUrl.replace(/\/+$/, "") + call.path);
  if (url.protocol !== "https:") throw new TypeError("baseUrl must be https");
  if (url.username || url.password || url.search || url.hash) {
    throw new TypeError("baseUrl must not hold credentials, a query or a fragment");
  }
  const response = await (call.fetch ?? fetch)(url, {
    method: "POST",
    headers: {
      "Content-Type": CONTENT_TYPE,
      Authorization: AUTHORIZATION_PREFIX + call.credential,
    },
    body: call.body,
    // A redirect would resend the position somewhere the caller did not name.
    redirect: "error",
    signal: call.signal ?? AbortSignal.timeout(10_000),
  });
  const status = response.status;
  const body: unknown = await response.json().catch(() => undefined);
  const data = (typeof body === "object" && body !== null ? body : {}) as Record<string, unknown>;
  const requestId = data["request_id"];
  if (typeof requestId !== "string") throw new UnexpectedResponseError(status);
  const retryAfter = Number(response.headers.get("retry-after") ?? Number.NaN);
  // The server sends seconds; an HTTP date from something in between is left out.
  const retry = Number.isFinite(retryAfter) ? { retryAfterSeconds: retryAfter } : {};
  return { status, data, requestId, retry };
}

// fetch quotes a header value it refuses, which would put a secret in the caller's logs.
const HEADER_SAFE = /^[A-Za-z0-9._~+/=-]+$/;

/**
 * Sends one position. It does not retry. Every contract status resolves; a network failure,
 * timeout or redirect rejects, and so does any other answer.
 */
export async function sendLocation(options: SendLocationOptions): Promise<SendLocationResult> {
  if (!HEADER_SAFE.test(options.token)) throw new TypeError("token is not a bearer token");
  const { status, data, requestId, retry } = await post({
    baseUrl: options.baseUrl,
    path: LOCATION_PATHS[options.product],
    credential: options.token,
    body: JSON.stringify(options.location),
    signal: options.signal,
    fetch: options.fetch,
  });
  if (status === 200 && typeof data["accepted"] === "boolean") {
    return { ok: true, accepted: data["accepted"], requestId };
  }
  if (!isErrorStatus(status)) throw new UnexpectedResponseError(status);
  return { ok: false, status, error: LOCATION_ERRORS[status], requestId, ...retry };
}

export type FindNearbyProvidersOptions = {
  /** The H4 origin. It must be HTTPS. */
  baseUrl: string;
  product: LocationProduct;
  /** This product's backend key. Server side only: never ship it to a browser or an app. */
  key: string;
  query: NearbyRequest;
  /** Replaces the default 10 second timeout. */
  signal?: AbortSignal;
  fetch?: typeof fetch;
};

export type FindNearbyProvidersResult =
  | {
      ok: true;
      outcome: "found";
      /** Closest first. Not filtered for qualifications, and nobody is assigned. */
      providers: string[];
      truncated: boolean;
      requestId: string;
    }
  /** The point is outside every market of the product. */
  | { ok: true; outcome: "outside_coverage"; requestId: string }
  | {
      ok: false;
      status: NearbyErrorStatus;
      error: NearbyErrorCode;
      requestId: string;
      /** Present on `throttled`. */
      retryAfterSeconds?: number;
    };

const isNearbyErrorStatus = (status: number): status is NearbyErrorStatus =>
  Object.hasOwn(NEARBY_ERRORS, status);

/**
 * Asks who is nearby, from a product backend. Same failure behaviour as `sendLocation`: a refusal
 * is `ok: false`, never an empty list.
 */
export async function findNearbyProviders(
  options: FindNearbyProvidersOptions,
): Promise<FindNearbyProvidersResult> {
  const { key } = options;
  if (
    !HEADER_SAFE.test(key) ||
    key.length < MIN_PRODUCT_KEY_BYTES ||
    key.length > MAX_PRODUCT_KEY_BYTES
  ) {
    throw new TypeError("key is not a product key");
  }
  const { status, data, requestId, retry } = await post({
    baseUrl: options.baseUrl,
    path: NEARBY_PATHS[options.product],
    credential: key,
    body: JSON.stringify(options.query),
    signal: options.signal,
    fetch: options.fetch,
  });
  if (status === 200) {
    const found = data as Partial<Extract<NearbyResponse, { outcome: "found" }>>;
    if (data["outcome"] === "outside_coverage") {
      return { ok: true, outcome: "outside_coverage", requestId };
    }
    const { providers, truncated } = found;
    if (
      data["outcome"] === "found" &&
      Array.isArray(providers) &&
      providers.every((provider) => typeof provider === "string") &&
      typeof truncated === "boolean"
    ) {
      return { ok: true, outcome: "found", providers, truncated, requestId };
    }
    throw new UnexpectedResponseError(status);
  }
  if (!isNearbyErrorStatus(status)) throw new UnexpectedResponseError(status);
  return { ok: false, status, error: NEARBY_ERRORS[status], requestId, ...retry };
}
