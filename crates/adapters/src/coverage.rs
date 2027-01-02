//! Market coverage and exact distance from PostGIS, under one product's runtime role.
//! The SQL functions in `supabase/migrations` make every geometry decision.
//! The login role needs membership of that product's `h4_<product>_runtime` role and nothing else.
use crate::database::Database;
use crate::directory::{DEADLINE, Session, connect, run};
use h4_core::Product;
use h4_geo::Point;
use tokio::runtime;
use tokio_postgres::{Row, types::ToSql};

/// The database gave no answer. Never treat this as "not covered".
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CoverageUnavailable;

/// Blocking client bound to one product. Call it off the async runtime. Nothing is cached.
///
/// The role is set once per session, so connect directly or through a session-mode pooler,
/// never a transaction-mode pooler.
pub struct Coverage {
    product: Product,
    database: Database,
    session: Option<Session>,
    runtime: Option<runtime::Runtime>,
}

const fn set_role(product: Product) -> &'static str {
    match product {
        Product::Bhive => "set role h4_bhive_runtime",
        Product::Recon => "set role h4_recon_runtime",
    }
}

impl Coverage {
    /// `product` must come from authenticated server context, never from request data.
    pub fn new(database: impl Into<Database>, product: Product) -> Self {
        let mut database = database.into();
        database
            .config
            .connect_timeout(DEADLINE)
            .options("-c statement_timeout=2000");
        Self {
            product,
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
    ) -> Result<Vec<Row>, CoverageUnavailable> {
        let unavailable = |_| CoverageUnavailable;
        if self.session.as_ref().is_none_or(|s| s.client.is_closed()) {
            let session = run(&self.runtime, connect(&self.database)).map_err(unavailable)?;
            // Kept only once the role is set, so no query can run as the login role.
            run(
                &self.runtime,
                session.client.batch_execute(set_role(self.product)),
            )
            .map_err(unavailable)?;
            self.session = Some(session);
        }
        let session = self.session.as_ref().ok_or(CoverageUnavailable)?;
        let result = run(&self.runtime, session.client.query(sql, params));
        if result.is_err() {
            // A timed-out connection is in an unknown state.
            self.session = None;
        }
        result.map_err(unavailable)
    }

    /// IDs, in ascending order, of this product's enabled markets with an enabled service area
    /// covering the point. Edges and vertices count as covered. Empty means outside every market.
    /// Area edges are geodesics, not lines of constant latitude.
    pub fn markets_covering(&mut self, point: Point) -> Result<Vec<String>, CoverageUnavailable> {
        let (lat, lng) = point.degrees();
        self.query(
            "select market_id from h4.markets_covering_point($1, $2, $3) order by market_id",
            &[&self.product.as_str(), &lat, &lng],
        )?
        .iter()
        .map(|row| row.try_get(0).map_err(|_| CoverageUnavailable))
        .collect()
    }

    /// WGS84 spheroid distance in meters. Use this, not `Point::distance_km`, for consequential
    /// radius decisions. It is not road distance.
    pub fn distance_m(&mut self, from: Point, to: Point) -> Result<f64, CoverageUnavailable> {
        let (from_lat, from_lng) = from.degrees();
        let (to_lat, to_lng) = to.degrees();
        let rows = self.query(
            "select h4.distance_m($1, $2, $3, $4)",
            &[&from_lat, &from_lng, &to_lat, &to_lng],
        )?;
        rows.first()
            .and_then(|row| row.try_get(0).ok())
            .ok_or(CoverageUnavailable)
    }
}

impl Drop for Coverage {
    fn drop(&mut self) {
        // Dropping a runtime the ordinary way panics inside an async context.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
