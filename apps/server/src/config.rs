//! Where the server connects and listens. `local` is unencrypted and stays on this machine. `hosted`
//! requires verified TLS to PostgreSQL and the issuer, and listens for a platform that terminates TLS.
use crate::nearby::KeyHash;
use h4_adapters::Database;
use h4_core::Product;
use std::{net::SocketAddr, path::PathBuf};
use tokio_postgres::config::Host;

pub enum Listener {
    /// HTTPS on 127.0.0.1 with the certificate in `directory`.
    Tls { port: u16, directory: PathBuf },
    /// Plain HTTP, only for use behind a platform's TLS-terminating proxy.
    Proxied { address: SocketAddr },
}

pub struct Nearby {
    pub product: Product,
    pub key: KeyHash,
    pub coverage: Database,
}

pub struct Config {
    pub issuer: String,
    /// PEM that signed the issuer's certificate, when no public authority did.
    pub issuer_authority: Option<Vec<u8>>,
    pub database: Database,
    pub redis_url: String,
    pub nearby: Vec<Nearby>,
    pub listener: Listener,
}

type Lookup<'a> = &'a dyn Fn(&str) -> Option<String>;

fn required(env: Lookup, name: &str, missing: &'static str) -> Result<String, &'static str> {
    env(name).filter(|v| !v.is_empty()).ok_or(missing)
}

fn authority(env: Lookup, name: &str) -> Result<Option<Vec<u8>>, &'static str> {
    env(name)
        .map(|path| std::fs::read(path).map_err(|_| "cannot read a certificate authority file"))
        .transpose()
}

fn port(env: Lookup) -> Result<Option<u16>, &'static str> {
    env("H4_PORT")
        .map(|v| v.parse().map_err(|_| "H4_PORT must be a port number"))
        .transpose()
}

/// Unencrypted, so the database must be on this machine.
fn local_database(url: &str) -> Result<Database, &'static str> {
    let database: tokio_postgres::Config = url.parse().map_err(|_| "invalid database URL")?;
    if database.get_hosts().is_empty()
        || !database
            .get_hosts()
            .iter()
            .all(|h| *h == Host::Tcp("127.0.0.1".into()))
        || !database.get_hostaddrs().is_empty()
    {
        return Err("database must be on 127.0.0.1");
    }
    Ok(database.into())
}

fn hosted_database(url: &str, authority: Option<&[u8]>) -> Result<Database, &'static str> {
    let database: tokio_postgres::Config = url.parse().map_err(|_| "invalid database URL")?;
    // The certificate is checked against the host name, so there must be one and nothing may bypass it.
    if database.get_hosts().is_empty()
        || !database
            .get_hosts()
            .iter()
            .all(|h| matches!(h, Host::Tcp(_)))
        || !database.get_hostaddrs().is_empty()
    {
        return Err("database URL must name a network host");
    }
    Database::verified(database, authority).map_err(|_| "invalid database certificate authority")
}

/// `rediss://` anywhere. Unencrypted only to this machine or a private-network service name, which has no dot
/// and starts with a letter.
fn hosted_redis(url: &str) -> Result<(), &'static str> {
    if url.starts_with("rediss://") {
        // Any fragment: the client drops tabs and newlines before reading `#insecure`.
        return match url.contains('#') {
            true => Err("Redis certificate checks cannot be turned off"),
            false => Ok(()),
        };
    }
    let rest = url
        .strip_prefix("redis://")
        .ok_or("H4_REDIS_URL must be a redis or rediss URL")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = host_port.split(':').next().unwrap_or("");
    let private = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    // A leading digit would allow an address written as one number, in decimal or hex.
    if host == "127.0.0.1" || (private && host.starts_with(|c: char| c.is_ascii_alphabetic())) {
        Ok(())
    } else {
        Err("use rediss:// for a Redis outside the private network")
    }
}

fn nearby(
    env: Lookup,
    database: &dyn Fn(&str) -> Result<Database, &'static str>,
) -> Result<Vec<Nearby>, &'static str> {
    let mut found: Vec<Nearby> = Vec::new();
    for product in [Product::Bhive, Product::Recon] {
        let name = product.as_str();
        let hash = env(&format!("H4_{name}_KEY_SHA256"));
        let url = env(&format!("H4_{name}_COVERAGE_DATABASE_URL"));
        match (hash, url) {
            (None, None) => {}
            (Some(hash), Some(url)) => {
                let key =
                    KeyHash::from_hex(&hash).ok_or("product key hash must be 64 hex characters")?;
                if found.iter().any(|other| other.key.same(&key)) {
                    return Err("each product needs its own key");
                }
                found.push(Nearby {
                    product,
                    key,
                    coverage: database(&url)?,
                });
            }
            _ => return Err("a nearby route needs both its key hash and its coverage database"),
        }
    }
    Ok(found)
}

impl Config {
    pub fn read(env: Lookup) -> Result<Self, &'static str> {
        match env("H4_ENV").as_deref() {
            Some("local") => Self::local(env),
            Some("hosted") => Self::hosted(env),
            _ => Err("H4_ENV must be local or hosted"),
        }
    }

    fn local(env: Lookup) -> Result<Self, &'static str> {
        let directory = PathBuf::from(required(env, "H4_LOCAL_DIR", "missing fixture directory")?)
            .canonicalize()
            .map_err(|_| "invalid fixture directory")?;
        let issuer = required(env, "H4_AUTH_ISSUER", "missing auth issuer")?;
        if issuer
            .strip_prefix("http://127.0.0.1:")
            .and_then(|p| p.parse::<u16>().ok())
            .is_none()
        {
            return Err("auth issuer must be http://127.0.0.1:<port>");
        }
        let url = required(env, "H4_DATABASE_URL", "missing database URL")?;
        Ok(Self {
            issuer,
            issuer_authority: None,
            database: local_database(&url)?,
            redis_url: format!("unix://{}", directory.join("redis.sock").display()),
            nearby: nearby(env, &local_database)?,
            listener: Listener::Tls {
                port: port(env)?.unwrap_or(0),
                directory,
            },
        })
    }

    fn hosted(env: Lookup) -> Result<Self, &'static str> {
        let issuer = required(env, "H4_AUTH_ISSUER", "missing auth issuer")?;
        if !issuer.starts_with("https://") || issuer.ends_with('/') {
            return Err("auth issuer must be an https URL without a trailing slash");
        }
        let database_authority = authority(env, "H4_DATABASE_CA_FILE")?;
        let database = |url: &str| hosted_database(url, database_authority.as_deref());
        let url = required(env, "H4_DATABASE_URL", "missing database URL")?;
        let redis_url = required(env, "H4_REDIS_URL", "missing Redis URL")?;
        hosted_redis(&redis_url)?;
        let port = port(env)?.ok_or("hosted mode needs H4_PORT")?;
        let host = env("H4_LISTEN_ADDRESS").unwrap_or_else(|| "0.0.0.0".into());
        let address = SocketAddr::new(
            host.parse()
                .map_err(|_| "H4_LISTEN_ADDRESS must be an IP address")?,
            port,
        );
        Ok(Self {
            issuer,
            issuer_authority: authority(env, "H4_ISSUER_CA_FILE")?,
            database: database(&url)?,
            redis_url,
            nearby: nearby(env, &database)?,
            listener: Listener::Proxied { address },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const HOSTED: [(&str, &str); 5] = [
        ("H4_ENV", "hosted"),
        ("H4_AUTH_ISSUER", "https://id.example.invalid/auth/v1"),
        (
            "H4_DATABASE_URL",
            "postgres://a:b@db.example.invalid/h4?sslmode=disable",
        ),
        ("H4_REDIS_URL", "redis://private-cache:6379"),
        ("H4_PORT", "10000"),
    ];

    fn read(change: Option<(&str, &str)>) -> Result<Config, &'static str> {
        let mut map: HashMap<&str, &str> = HOSTED.into_iter().collect();
        map.extend(change);
        Config::read(&|name| map.get(name).map(|value| (*value).to_owned()))
    }

    #[test]
    fn hosted_listens_for_a_proxy() {
        let config = read(None).expect("valid hosted settings");
        assert!(matches!(
            config.listener,
            Listener::Proxied { address } if address.to_string() == "0.0.0.0:10000"
        ));
        assert!(config.nearby.is_empty());
    }

    #[test]
    fn hosted_refuses_unencrypted_or_unnamed_services() {
        for change in [
            ("H4_AUTH_ISSUER", "http://id.example.invalid"),
            ("H4_AUTH_ISSUER", "https://id.example.invalid/"),
            ("H4_DATABASE_URL", "postgres://a:b@%2Fvar%2Frun/h4"),
            ("H4_DATABASE_URL", "postgres://a:b@db/h4?hostaddr=10.0.0.1"),
            ("H4_REDIS_URL", "redis://cache.example.invalid:6379"),
            ("H4_REDIS_URL", "redis://10.0.0.5"),
            ("H4_REDIS_URL", "redis://private-cache@8.8.8.8"),
            ("H4_REDIS_URL", "redis://134744072"),
            ("H4_REDIS_URL", "redis://0x08080808"),
            ("H4_REDIS_URL", "rediss://cache.example.invalid/#inse\tcure"),
            ("H4_REDIS_URL", "redis://[2001:db8::1]:6379"),
            ("H4_REDIS_URL", "rediss://cache.example.invalid/#insecure"),
            ("H4_REDIS_URL", "unix:///tmp/redis.sock"),
            ("H4_PORT", ""),
        ] {
            assert!(read(Some(change)).is_err(), "{change:?}");
        }
        for url in [
            "rediss://u:p@cache.example.invalid:6380",
            "redis://127.0.0.1:1",
        ] {
            assert!(read(Some(("H4_REDIS_URL", url))).is_ok(), "{url}");
        }
    }

    #[test]
    fn a_mode_must_be_chosen() {
        assert!(read(Some(("H4_ENV", "production"))).is_err());
        assert!(Config::read(&|_| None).is_err());
    }
}
