use h4_auth::{AuthError, Membership, Verifier, authorize};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode, jwk::Jwk};
use serde_json::{Value, json};
use std::{
    process::Command,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

const USER: &str = "11111111-1111-4111-8111-111111111111";
const SESSION: &str = "22222222-2222-4222-8222-222222222222";

fn openssl(args: &[&str]) -> Vec<u8> {
    let output = Command::new("openssl").args(args).output().unwrap();
    assert!(output.status.success());
    output.stdout
}
fn signer(algorithm: Algorithm) -> &'static EncodingKey {
    static RSA: OnceLock<EncodingKey> = OnceLock::new();
    static EC: OnceLock<EncodingKey> = OnceLock::new();
    match algorithm {
        Algorithm::RS256 => {
            RSA.get_or_init(|| EncodingKey::from_rsa_pem(&openssl(&["genrsa", "2048"])).unwrap())
        }
        _ => EC.get_or_init(|| {
            let pem = openssl(&[
                "genpkey",
                "-algorithm",
                "EC",
                "-pkeyopt",
                "ec_paramgen_curve:P-256",
            ]);
            EncodingKey::from_ec_pem(&pem).unwrap()
        }),
    }
}
fn jwk(algorithm: Algorithm, kid: &str) -> Value {
    let mut key = Jwk::from_encoding_key(signer(algorithm), algorithm).unwrap();
    key.common.key_id = Some(kid.into());
    serde_json::to_value(key).unwrap()
}
fn set(keys: &[Value]) -> String {
    json!({ "keys": keys }).to_string()
}
fn verifier() -> Verifier {
    let keys = [jwk(Algorithm::ES256, "ec"), jwk(Algorithm::RS256, "rsa")];
    Verifier::new("issuer", "authenticated", &set(&keys)).unwrap()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
/// The claim set Supabase Auth issues: no nbf.
fn claims() -> Value {
    json!({"iss":"issuer", "aud":"authenticated", "sub":USER, "session_id":SESSION,
           "role":"authenticated", "is_anonymous":false, "iat":now(), "exp":now() + 300})
}
fn token(claims: &Value, algorithm: Algorithm, kid: Option<&str>) -> String {
    let mut header = Header::new(algorithm);
    header.kid = kid.map(str::to_owned);
    encode(&header, claims, signer(algorithm)).unwrap()
}
fn es256(claims: &Value) -> String {
    token(claims, Algorithm::ES256, Some("ec"))
}

#[test]
fn accepts_es256_and_rs256_supabase_tokens() {
    let verifier = verifier();
    for (algorithm, kid) in [(Algorithm::ES256, "ec"), (Algorithm::RS256, "rsa")] {
        let identity = verifier
            .verify(&token(&claims(), algorithm, Some(kid)))
            .unwrap();
        assert_eq!(identity.user_id.to_string(), USER);
        assert_eq!(identity.session_id.to_string(), SESSION);
        assert_eq!(format!("{identity:?}"), "Identity([REDACTED])");
    }
}
#[test]
fn rejects_bad_claims() {
    let verifier = verifier();
    for field in ["iss", "aud", "sub", "exp", "role", "session_id"] {
        let mut c = claims();
        c.as_object_mut().unwrap().remove(field);
        assert_eq!(
            verifier.verify(&es256(&c)),
            Err(AuthError::Invalid),
            "missing {field}"
        );
    }
    for (field, value) in [
        ("iss", json!("other")),
        ("aud", json!("other")),
        ("sub", json!("not-a-uuid")),
        ("session_id", json!("")),
        ("role", json!("service_role")),
        ("role", json!("anon")),
        ("is_anonymous", json!(true)),
        ("exp", json!(1)),
        ("nbf", json!(u32::MAX)),
    ] {
        let mut c = claims();
        c[field] = value;
        assert_eq!(
            verifier.verify(&es256(&c)),
            Err(AuthError::Invalid),
            "{field}"
        );
    }
}
#[test]
fn rejects_unknown_keys_swapped_algorithms_and_tampering() {
    let verifier = verifier();
    assert_eq!(
        verifier.verify(&token(&claims(), Algorithm::ES256, None)),
        Err(AuthError::Invalid)
    );
    assert_eq!(
        verifier.verify(&token(&claims(), Algorithm::ES256, Some("rotated"))),
        Err(AuthError::UnknownKey)
    );
    assert_eq!(
        verifier.verify(&token(&claims(), Algorithm::ES256, Some("rsa"))),
        Err(AuthError::Invalid)
    );
    let signed = es256(&claims());
    let mut parts: Vec<_> = signed.split('.').collect();
    parts[1] = "e30";
    assert_eq!(verifier.verify(&parts.join(".")), Err(AuthError::Invalid));
}
#[test]
fn rejects_unsafe_key_sets() {
    let good = jwk(Algorithm::ES256, "ec");
    let mut private = good.clone();
    private["d"] = json!("secret");
    let symmetric = json!({"kty":"oct", "kid":"hs", "alg":"HS256", "k":"c2VjcmV0"});
    for keys in [
        vec![],
        vec![good.clone(), good.clone()],
        vec![private],
        vec![good.clone(), symmetric],
    ] {
        assert!(matches!(
            Verifier::new("issuer", "authenticated", &set(&keys)),
            Err(AuthError::Invalid)
        ));
    }
}

fn membership() -> Membership {
    Membership {
        product: "BHIVE".into(),
        provider_id: "provider".into(),
        role: "provider".into(),
        active: true,
        on_duty: true,
        consent: true,
        capacity: 2,
        valid_until: now() + 300,
    }
}
#[test]
fn authorizes_only_one_current_membership() {
    let (key, capacity) = authorize(&[membership()]).unwrap();
    assert_eq!(key.provider_id(), "provider");
    assert_eq!(key.product().as_str(), "BHIVE");
    assert_eq!(capacity, 2);
    assert_eq!(authorize(&[]), Err(AuthError::Denied));
    let mut inactive = membership();
    inactive.active = false;
    assert_eq!(authorize(&[membership(), inactive]), Err(AuthError::Denied));
    let changes: [fn(&mut Membership); 8] = [
        |m| m.active = false,
        |m| m.on_duty = false,
        |m| m.consent = false,
        |m| m.capacity = 0,
        |m| m.role = "staff".into(),
        |m| m.valid_until = 1,
        |m| m.product = "unknown".into(),
        |m| m.provider_id = String::new(),
    ];
    for change in changes {
        let mut m = membership();
        change(&mut m);
        assert_eq!(authorize(&[m]), Err(AuthError::Denied));
    }
}
