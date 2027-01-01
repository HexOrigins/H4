// Generated from crates/contracts. Do not edit.
// Regenerate: H4_WRITE_CONTRACT=1 cargo test -p h4-contracts

export type LocationRequest = { lat: number, lng: number, accuracy_m: number, 
/**
 * RFC 3339 with an explicit offset.
 */
observed_at: string, };

export type LocationAccepted = { 
/**
 * False for a duplicate or older observation, which changes nothing.
 */
accepted: boolean, request_id: string, };

export type LocationRefused = { request_id: string, };

export type NearbyRequest = { lat: number, lng: number, 
/**
 * Straight-line radius in metres, above 0 and at most [`MAX_NEARBY_RADIUS_M`].
 */
radius_m: number, 
/**
 * From 1 to [`MAX_NEARBY_LIMIT`]; [`DEFAULT_NEARBY_LIMIT`] when left out.
 */
limit?: number, };

export type NearbyResponse = { "outcome": "found", 
/**
 * Provider references, closest first. The product filters for qualifications and assigns.
 */
providers: Array<string>, 
/**
 * More providers matched than were returned.
 */
truncated: boolean, request_id: string, } | { "outcome": "outside_coverage", request_id: string, };

export const API_VERSION = "v1";
export const CONTENT_TYPE = "application/json";
export const AUTHORIZATION_PREFIX = "Bearer ";
export const REQUEST_ID_HEADER = "x-request-id";
export const CACHE_CONTROL = "no-store";
export const MAX_BODY_BYTES = 2048;
export const MAX_TOKEN_BYTES = 4096;
export const RETRY_AFTER_SECONDS = 2;
export const MIN_PRODUCT_KEY_BYTES = 32;
export const MAX_PRODUCT_KEY_BYTES = 256;
export const MAX_NEARBY_RADIUS_M = 50000;
export const DEFAULT_NEARBY_LIMIT = 50;
export const MAX_NEARBY_LIMIT = 500;

export const LOCATION_PATHS = {
  bhive: "/v1/bhive/locations",
  recon: "/v1/recon/locations",
} as const;
export type LocationProduct = keyof typeof LOCATION_PATHS;

export const LOCATION_ERRORS = {
  400: "bad_request",
  401: "unauthorized",
  403: "forbidden",
  408: "timeout",
  413: "too_large",
  415: "unsupported_content_type",
  422: "invalid_observation",
  429: "throttled",
  503: "unavailable",
} as const;
export type LocationErrorStatus = keyof typeof LOCATION_ERRORS;
export type LocationErrorCode = (typeof LOCATION_ERRORS)[LocationErrorStatus];

export const NEARBY_PATHS = {
  bhive: "/v1/bhive/providers/nearby",
  recon: "/v1/recon/providers/nearby",
} as const;

export const NEARBY_ERRORS = {
  400: "bad_request",
  401: "unauthorized",
  408: "timeout",
  413: "too_large",
  415: "unsupported_content_type",
  422: "invalid_request",
  429: "throttled",
  503: "unavailable",
} as const;
export type NearbyErrorStatus = keyof typeof NEARBY_ERRORS;
export type NearbyErrorCode = (typeof NEARBY_ERRORS)[NearbyErrorStatus];
