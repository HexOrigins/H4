//! How to reach PostgreSQL: unencrypted on this machine, or over verified TLS anywhere else.
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, pem::PemObject},
};
use std::sync::Arc;
use tokio_postgres::{Config, config::SslMode};
use tokio_postgres_rustls::MakeRustlsConnect;

/// The certificate authority file held no usable certificate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidAuthority;

#[derive(Clone)]
pub struct Database {
    pub(crate) config: Config,
    pub(crate) tls: Option<MakeRustlsConnect>,
}

/// Unencrypted: the caller must restrict `config` to a database on this machine.
impl From<Config> for Database {
    fn from(config: Config) -> Self {
        Self { config, tls: None }
    }
}

impl Database {
    /// TLS is required, and the certificate and host name are checked. With `authority` (PEM), only
    /// certificates it signed are accepted; without it, the public roots.
    pub fn verified(
        mut config: Config,
        authority: Option<&[u8]>,
    ) -> Result<Self, InvalidAuthority> {
        let mut roots = RootCertStore::empty();
        match authority {
            Some(pem) => {
                for certificate in CertificateDer::pem_slice_iter(pem) {
                    roots
                        .add(certificate.map_err(|_| InvalidAuthority)?)
                        .map_err(|_| InvalidAuthority)?;
                }
            }
            None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
        }
        if roots.is_empty() {
            return Err(InvalidAuthority);
        }
        let tls = ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|_| InvalidAuthority)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        // Never fall back to plain text, whatever the URL asked for.
        config.ssl_mode(SslMode::Require);
        Ok(Self {
            config,
            tls: Some(MakeRustlsConnect::new(tls)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_cannot_turn_encryption_off() {
        let config: Config = "postgres://a:b@db.example.invalid/h4?sslmode=disable"
            .parse()
            .unwrap();
        let database = Database::verified(config, None).unwrap();
        assert_eq!(database.config.get_ssl_mode(), SslMode::Require);
    }
}
