use h4_core::{Product, ProductParseError, ProviderKey, ProviderKeyError};
use std::{collections::HashSet, str::FromStr};

#[test]
fn product_values_match_legacy_contract() {
    assert_eq!(Product::from_str("BHIVE"), Ok(Product::Bhive));
    assert_eq!(Product::from_str("RECON"), Ok(Product::Recon));
    assert_eq!(Product::Bhive.as_str(), "BHIVE");
    assert_eq!(Product::Recon.to_string(), "RECON");
    assert_eq!(Product::from_str("bhive"), Err(ProductParseError));
}

#[test]
fn keys_are_validated_and_product_scoped() {
    let bhive = ProviderKey::new(Product::Bhive, "aZ09._:-").unwrap();
    let recon = ProviderKey::new(Product::Recon, "aZ09._:-").unwrap();
    assert_eq!(bhive.product(), Product::Bhive);
    assert_eq!(bhive.provider_id(), "aZ09._:-");
    assert_ne!(bhive, recon);
    assert_eq!(HashSet::from([bhive, recon]).len(), 2);
    assert!(ProviderKey::new(Product::Bhive, "x".repeat(128)).is_ok());
    for invalid in [
        "".to_owned(),
        "x".repeat(129),
        "has space".into(),
        "é".into(),
        "x\n".into(),
        "x/y".into(),
    ] {
        assert_eq!(
            ProviderKey::new(Product::Bhive, invalid),
            Err(ProviderKeyError::InvalidProviderId)
        );
    }
}

#[test]
fn debug_and_errors_do_not_disclose_provider_id() {
    let key = ProviderKey::new(Product::Bhive, "sensitive-provider").unwrap();
    assert!(!format!("{key:?}").contains("sensitive-provider"));
    let error = ProviderKey::new(Product::Bhive, "sensitive provider").unwrap_err();
    assert!(!format!("{error:?} {error}").contains("sensitive provider"));
}
