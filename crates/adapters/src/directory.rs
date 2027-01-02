//! Reads current provider authorization from PostgreSQL through four narrow functions.
//! The login role needs membership of `h4_authz` and nothing else.
use crate::database::Database;
use h4_auth::{Identity, Membership};
use h4_core::{Product, ProviderKey};
use std::{collections::HashMap, future::Future, future::poll_fn, str::FromStr, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::{runtime, sync::mpsc, time::timeout};
use tokio_postgres::{AsyncMessage, Client, Connection, NoTls, Row, types::ToSql};

/// Enforced on this side, so a database that stops answering cannot hang the caller.
pub(crate) const DEADLINE: Duration = Duration::from_secs(3);
const POLL: Duration = Duration::from_secs(5);
/// The limit in `h4.pending_provider_changes`.
const BATCH: usize = 500;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DirectoryUnavailable;

pub(crate) struct Session {
    pub(crate) client: Client,
    notices: mpsc::UnboundedReceiver<()>,
}

/// Blocking client. Call it off the async runtime. Nothing is cached: every answer is current.
pub struct Directory {
    database: Database,
    session: Option<Session>,
    runtime: Option<runtime::Runtime>,
}

pub(crate) fn run<T>(
    runtime: &Option<runtime::Runtime>,
    work: impl Future<Output = Result<T, tokio_postgres::Error>>,
) -> Result<T, DirectoryUnavailable> {
    runtime
        .as_ref()
        .ok_or(DirectoryUnavailable)?
        .block_on(async { timeout(DEADLINE, work).await })
        .map_err(|_| DirectoryUnavailable)?
        .map_err(|_| DirectoryUnavailable)
}

pub(crate) async fn connect(database: &Database) -> Result<Session, tokio_postgres::Error> {
    match &database.tls {
        Some(tls) => {
            let (client, connection) = database.config.connect(tls.clone()).await?;
            Ok(session(client, connection))
        }
        None => {
            let (client, connection) = database.config.connect(NoTls).await?;
            Ok(session(client, connection))
        }
    }
}

fn session<S, T>(client: Client, mut connection: Connection<S, T>) -> Session
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (send, notices) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(Ok(message)) = poll_fn(|cx| connection.poll_message(cx)).await {
            if matches!(message, AsyncMessage::Notification(_)) && send.send(()).is_err() {
                break;
            }
        }
    });
    Session { client, notices }
}

impl Directory {
    pub fn new(database: impl Into<Database>) -> Self {
        let mut database = database.into();
        database
            .config
            .connect_timeout(DEADLINE)
            .options("-c statement_timeout=2000");
        Self {
            database,
            session: None,
            runtime: runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok(),
        }
    }
    fn query(
        &mut self,
        sql: &str,
        params: &[&(dyn ToSql + Sync)],
    ) -> Result<Vec<Row>, DirectoryUnavailable> {
        if self.session.as_ref().is_none_or(|s| s.client.is_closed()) {
            self.session = Some(run(&self.runtime, connect(&self.database))?);
        }
        let session = self.session.as_ref().ok_or(DirectoryUnavailable)?;
        let result = run(&self.runtime, session.client.query(sql, params));
        if result.is_err() {
            // A timed-out connection is in an unknown state.
            self.session = None;
        }
        result
    }
    /// A user's membership in one product, if their sign-in session is still live. Other products are not read.
    pub fn memberships(
        &mut self,
        product: Product,
        identity: Identity,
    ) -> Result<Vec<Membership>, DirectoryUnavailable> {
        let rows = self.query(
            "select product, provider_ref, role, active, on_duty, consent, capacity, valid_until \
             from h4.session_memberships($1, $2, $3)",
            &[&product.as_str(), &identity.user_id, &identity.session_id],
        )?;
        rows.iter()
            .map(|row| {
                let bad = |_| DirectoryUnavailable;
                Ok(Membership {
                    product: row.try_get(0).map_err(bad)?,
                    provider_id: row.try_get(1).map_err(bad)?,
                    role: row.try_get(2).map_err(bad)?,
                    active: row.try_get(3).map_err(bad)?,
                    on_duty: row.try_get(4).map_err(bad)?,
                    consent: row.try_get(5).map_err(bad)?,
                    capacity: u16::try_from(row.try_get::<_, i32>(6).map_err(bad)?)
                        .map_err(|_| DirectoryUnavailable)?,
                    valid_until: u64::try_from(row.try_get::<_, i64>(7).map_err(bad)?)
                        .map_err(|_| DirectoryUnavailable)?,
                })
            })
            .collect()
    }
    /// Whether this provider's stored position may be shown now: duty, consent, capacity, status and a
    /// live sign-in, all read fresh.
    pub fn visible(&mut self, key: &ProviderKey) -> Result<bool, DirectoryUnavailable> {
        let rows = self.query(
            "select h4.provider_visible($1, $2)",
            &[&key.product().as_str(), &key.provider_id()],
        )?;
        rows.first()
            .and_then(|row| row.try_get(0).ok())
            .ok_or(DirectoryUnavailable)
    }
    /// `visible` for many providers of one product in one query, answered in the order given.
    pub fn visible_batch(
        &mut self,
        product: Product,
        keys: &[ProviderKey],
    ) -> Result<Vec<bool>, DirectoryUnavailable> {
        if keys.iter().any(|key| key.product() != product) {
            return Err(DirectoryUnavailable);
        }
        let ids: Vec<&str> = keys.iter().map(ProviderKey::provider_id).collect();
        let rows = self.query(
            "select h4.provider_visible($1, t.ref) \
             from unnest($2::text[]) with ordinality as t(ref, n) order by t.n",
            &[&product.as_str(), &ids],
        )?;
        rows.iter()
            .map(|row| row.try_get(0).map_err(|_| DirectoryUnavailable))
            .collect()
    }
    /// Blocks, handing each provider that is no longer visible to `remove` until the database fails. Its change
    /// is acknowledged when `remove` returns true; otherwise it is retried. Changes queued while disconnected are
    /// delivered on the next call. `ready` runs once the listener is established.
    pub fn watch(
        &mut self,
        ready: impl FnOnce(),
        mut remove: impl FnMut(&ProviderKey) -> bool,
    ) -> Result<(), DirectoryUnavailable> {
        self.query("listen h4_provider_changed", &[])?;
        ready();
        loop {
            let pending = self.query(
                "select id, product, provider_ref, visible from h4.pending_provider_changes()",
                &[],
            )?;
            let full = pending.len() == BATCH;
            let mut done: Vec<i64> = Vec::new();
            // One removal per provider, however many changes it has queued.
            let mut removals: HashMap<(String, String), bool> = HashMap::new();
            let mut failed = false;
            for row in &pending {
                let bad = |_| DirectoryUnavailable;
                let id = row.try_get(0).map_err(bad)?;
                let change: (String, String) =
                    (row.try_get(1).map_err(bad)?, row.try_get(2).map_err(bad)?);
                let visible: bool = row.try_get(3).map_err(bad)?;
                // An unusable row can never match a stored position, so it is cleared.
                let handled = visible
                    || *removals
                        .entry(change)
                        .or_insert_with_key(|(product, reference)| {
                            Product::from_str(product)
                                .ok()
                                .and_then(|product| ProviderKey::new(product, reference).ok())
                                .is_none_or(|key| remove(&key))
                        });
                if handled {
                    done.push(id);
                } else {
                    failed = true;
                }
            }
            if !done.is_empty() {
                self.query("select h4.ack_provider_changes($1)", &[&done])?;
            }
            // Keep draining a backlog; a failure waits so it cannot spin.
            if full && !failed {
                continue;
            }
            // Wakes on a notice, or polls so a silent listener is found and failed changes are retried.
            let session = self.session.as_mut().ok_or(DirectoryUnavailable)?;
            let runtime = self.runtime.as_ref().ok_or(DirectoryUnavailable)?;
            let closed = runtime.block_on(async {
                matches!(timeout(POLL, session.notices.recv()).await, Ok(None))
            });
            if closed {
                self.session = None;
                return Err(DirectoryUnavailable);
            }
            while session.notices.try_recv().is_ok() {}
        }
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        // Dropping a runtime the ordinary way panics inside the server's async context.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
