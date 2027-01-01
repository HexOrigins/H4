//! Writes `packages/contracts/src/index.ts`, and fails when the committed copy is stale.
use super::*;
use std::{fmt::Write, path::Path};
use ts_rs::{Config, TS};

fn render() -> String {
    let config = Config::default();
    let mut out = String::from(
        "// Generated from crates/contracts. Do not edit.\n\
         // Regenerate: H4_WRITE_CONTRACT=1 cargo test -p h4-contracts\n\n",
    );
    for declaration in [
        LocationRequest::decl(&config),
        LocationAccepted::decl(&config),
        LocationRefused::decl(&config),
        NearbyRequest::decl(&config),
        NearbyResponse::decl(&config),
    ] {
        writeln!(out, "export {declaration}\n").unwrap();
    }
    for (name, value) in [
        ("API_VERSION", VERSION),
        ("CONTENT_TYPE", CONTENT_TYPE),
        ("AUTHORIZATION_PREFIX", AUTHORIZATION_PREFIX),
        ("REQUEST_ID_HEADER", REQUEST_ID_HEADER),
        ("CACHE_CONTROL", CACHE_CONTROL),
    ] {
        writeln!(out, "export const {name} = {value:?};").unwrap();
    }
    for (name, value) in [
        ("MAX_BODY_BYTES", MAX_BODY_BYTES),
        ("MAX_TOKEN_BYTES", MAX_TOKEN_BYTES),
        ("RETRY_AFTER_SECONDS", RETRY_AFTER_SECONDS as usize),
        ("MIN_PRODUCT_KEY_BYTES", MIN_PRODUCT_KEY_BYTES),
        ("MAX_PRODUCT_KEY_BYTES", MAX_PRODUCT_KEY_BYTES),
        ("MAX_NEARBY_RADIUS_M", MAX_NEARBY_RADIUS_M as usize),
        ("DEFAULT_NEARBY_LIMIT", DEFAULT_NEARBY_LIMIT as usize),
        ("MAX_NEARBY_LIMIT", MAX_NEARBY_LIMIT as usize),
    ] {
        writeln!(out, "export const {name} = {value};").unwrap();
    }
    out.push_str("\nexport const LOCATION_PATHS = {\n");
    for product in [Product::Bhive, Product::Recon] {
        let key = product.as_str().to_lowercase();
        writeln!(out, "  {key}: {:?},", location_path(product)).unwrap();
    }
    out.push_str("} as const;\nexport type LocationProduct = keyof typeof LOCATION_PATHS;\n");
    out.push_str("\nexport const LOCATION_ERRORS = {\n");
    for error in LocationError::ALL {
        writeln!(out, "  {}: {:?},", error.status(), error.code()).unwrap();
    }
    out.push_str(
        "} as const;\n\
         export type LocationErrorStatus = keyof typeof LOCATION_ERRORS;\n\
         export type LocationErrorCode = (typeof LOCATION_ERRORS)[LocationErrorStatus];\n",
    );
    out.push_str("\nexport const NEARBY_PATHS = {\n");
    for product in [Product::Bhive, Product::Recon] {
        let key = product.as_str().to_lowercase();
        writeln!(out, "  {key}: {:?},", nearby_path(product)).unwrap();
    }
    out.push_str("} as const;\n");
    out.push_str("\nexport const NEARBY_ERRORS = {\n");
    for error in NearbyError::ALL {
        writeln!(out, "  {}: {:?},", error.status(), error.code()).unwrap();
    }
    out.push_str(
        "} as const;\n\
         export type NearbyErrorStatus = keyof typeof NEARBY_ERRORS;\n\
         export type NearbyErrorCode = (typeof NEARBY_ERRORS)[NearbyErrorStatus];\n",
    );
    out
}

#[test]
fn typescript_is_current() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/contracts/src/index.ts");
    let expected = render();
    if std::env::var_os("H4_WRITE_CONTRACT").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    assert!(
        std::fs::read_to_string(&path).unwrap_or_default() == expected,
        "packages/contracts/src/index.ts is stale; run H4_WRITE_CONTRACT=1 cargo test -p h4-contracts"
    );
}

#[test]
fn request_refuses_unknown_fields() {
    let body = r#"{"lat":1,"lng":2,"accuracy_m":3,"observed_at":"2026-12-31T00:00:00Z"}"#;
    assert!(serde_json::from_str::<LocationRequest>(body).is_ok());
    let extra = body.replace('{', r#"{"product":"RECON","#);
    assert!(serde_json::from_str::<LocationRequest>(&extra).is_err());
    let extra = body.replace('{', r#"{"provider_id":"x","#);
    assert!(serde_json::from_str::<LocationRequest>(&extra).is_err());
}

#[test]
fn requests_must_be_objects_with_known_fields() {
    let array = br#"[1,2,3,"2026-12-31T00:00:00Z"]"#;
    assert!(parse_object::<LocationRequest>(array).is_none());
    assert!(parse_object::<NearbyRequest>(b"[1,2,3,4]").is_none());
    assert!(parse_object::<NearbyRequest>(br#" {"lat":1,"lng":2,"radius_m":3}"#).is_some());
    let extra = br#"{"lat":1,"lng":2,"radius_m":3,"product":"RECON"}"#;
    assert!(parse_object::<NearbyRequest>(extra).is_none());
}
