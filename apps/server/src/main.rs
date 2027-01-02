mod health;
mod ingest;
mod keys;
mod limits;
mod nearby;
mod revocation;
use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use h4_adapters::{Coverage, Directory};
use h4_contracts::{
    AUTHORIZATION_PREFIX, CACHE_CONTROL, CONTENT_TYPE, LocationAccepted, LocationError,
    LocationRefused, MAX_BODY_BYTES, MAX_TOKEN_BYTES, NearbyError, NearbyResponse,
    REQUEST_ID_HEADER, RETRY_AFTER_SECONDS, location_path, nearby_path,
};
use h4_core::Product;
use ingest::{Gate, Service};
use keys::Keys;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::{Mutex, Semaphore};
use tokio_postgres::config::Host;

type Shared = Arc<Mutex<Service>>;

/// One JSON content type, no query string.
enum Shape {
    Query,
    ContentType,
}
fn check_shape(request: &Request) -> Result<(), Shape> {
    if request.uri().query().is_some() {
        return Err(Shape::Query);
    }
    let headers = request.headers();
    if headers.get_all(header::CONTENT_TYPE).iter().count() != 1
        || headers[header::CONTENT_TYPE] != CONTENT_TYPE
    {
        return Err(Shape::ContentType);
    }
    Ok(())
}
/// The credential of the one `Authorization` header, or empty, which nothing accepts.
fn bearer(request: &Request) -> String {
    let mut values = request.headers().get_all(header::AUTHORIZATION).iter();
    values
        .next()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix(AUTHORIZATION_PREFIX))
        .filter(|t| t.len() <= MAX_TOKEN_BYTES && values.next().is_none())
        .unwrap_or("")
        .to_owned()
}
enum Body {
    Slow,
    TooLarge,
}
async fn read_body(request: Request) -> Result<axum::body::Bytes, Body> {
    tokio::time::timeout(
        Duration::from_secs(3),
        to_bytes(request.into_body(), MAX_BODY_BYTES),
    )
    .await
    .map_err(|_| Body::Slow)?
    .map_err(|_| Body::TooLarge)
}

/// Room for every provider of a large pilot to report at once.
const MAX_QUEUED_UPDATES: usize = 1024;

async fn process(
    gate: Arc<Gate>,
    state: Shared,
    product: Product,
    request: Request,
) -> Result<bool, LocationError> {
    check_shape(&request).map_err(|shape| match shape {
        Shape::Query => LocationError::BadRequest,
        Shape::ContentType => LocationError::UnsupportedContentType,
    })?;
    let token = bearer(&request);
    let body = read_body(request).await.map_err(|body| match body {
        Body::Slow => LocationError::Timeout,
        Body::TooLarge => LocationError::TooLarge,
    })?;
    // Bounded apart from the update queue, because a slow signing-key fetch holds every verification.
    // The task keeps its place even if the caller leaves.
    static ADMITTING: Semaphore = Semaphore::const_new(MAX_QUEUED_UPDATES);
    let place = ADMITTING
        .try_acquire()
        .map_err(|_| LocationError::Unavailable)?;
    let identity = tokio::task::spawn_blocking(move || {
        let _place = place;
        gate.admit(&token)
    })
    .await
    .map_err(|_| LocationError::Unavailable)??;
    // Providers report at the same moments, so updates queue briefly; a longer wait is overload.
    static QUEUE: Semaphore = Semaphore::const_new(MAX_QUEUED_UPDATES);
    let _place = QUEUE
        .try_acquire()
        .map_err(|_| LocationError::Unavailable)?;
    let mut service = tokio::time::timeout(Duration::from_secs(1), state.lock_owned())
        .await
        .map_err(|_| LocationError::Unavailable)?;
    tokio::task::spawn_blocking(move || service.update(product, identity, &body))
        .await
        .map_err(|_| LocationError::Unavailable)?
}
async fn search(
    route: &nearby::Route,
    request: Request,
    id: String,
) -> Result<NearbyResponse, NearbyError> {
    check_shape(&request).map_err(|shape| match shape {
        Shape::Query => NearbyError::BadRequest,
        Shape::ContentType => NearbyError::UnsupportedContentType,
    })?;
    // Authenticated before the body is read or any store is touched.
    route.admit(&bearer(&request))?;
    let body = read_body(request).await.map_err(|body| match body {
        Body::Slow => NearbyError::Timeout,
        Body::TooLarge => NearbyError::TooLarge,
    })?;
    // A short queue for a backend's concurrent searches; the rate limit bounds its length.
    let mut service =
        tokio::time::timeout(Duration::from_secs(1), route.search.clone().lock_owned())
            .await
            .map_err(|_| NearbyError::Unavailable)?;
    tokio::task::spawn_blocking(move || service.find(&body, id))
        .await
        .map_err(|_| NearbyError::Unavailable)?
}
fn refused(status: u16, id: &str) -> Response {
    let status = Status::from_u16(status).expect("contract status");
    let body = LocationRefused {
        request_id: id.to_owned(),
    };
    let mut response = (status, Json(body)).into_response();
    if status == Status::TOO_MANY_REQUESTS {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, RETRY_AFTER_SECONDS.into());
    }
    response
}
fn stamp(mut response: Response, id: &str) -> Response {
    let headers = response.headers_mut();
    headers.insert(REQUEST_ID_HEADER, id.parse().expect("UUID header"));
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
}
async fn handle(gate: Arc<Gate>, product: Product, state: Shared, request: Request) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let response = match process(gate, state, product, request).await {
        Ok(accepted) => Json(LocationAccepted {
            accepted,
            request_id: id.clone(),
        })
        .into_response(),
        Err(error) => refused(error.status(), &id),
    };
    stamp(response, &id)
}
async fn handle_nearby(route: Arc<nearby::Route>, request: Request) -> Response {
    let id = uuid::Uuid::new_v4().to_string();
    let response = match search(&route, request, id.clone()).await {
        Ok(found) => Json(found).into_response(),
        Err(error) => refused(error.status(), &id),
    };
    stamp(response, &id)
}

fn health(up: bool) -> Response {
    let status = if up {
        Status::OK
    } else {
        Status::SERVICE_UNAVAILABLE
    };
    let mut response = status.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
}

/// Resolves on SIGTERM or Ctrl-C.
fn stop_signal() -> Result<impl Future<Output = ()>, &'static str> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = signal(SignalKind::terminate()).map_err(|_| "signal handler failed")?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(|_| "signal handler failed")?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// `H4_PORT`, or 0 for any free port.
fn port() -> Result<u16, &'static str> {
    match std::env::var_os("H4_PORT") {
        None => Ok(0),
        Some(value) => value
            .to_str()
            .and_then(|v| v.parse().ok())
            .ok_or("H4_PORT must be a port number"),
    }
}

/// Neither connection is encrypted, so the database must be on this machine.
fn local_database(variable: &str) -> Result<tokio_postgres::Config, &'static str> {
    let database: tokio_postgres::Config = std::env::var(variable)
        .map_err(|_| "missing database URL")?
        .parse()
        .map_err(|_| "invalid database URL")?;
    if !database
        .get_hosts()
        .iter()
        .all(|h| *h == Host::Tcp("127.0.0.1".into()))
        || database.get_hosts().is_empty()
        || !database.get_hostaddrs().is_empty()
    {
        return Err("database must be on 127.0.0.1");
    }
    Ok(database)
}

/// A product's nearby route exists only when both its key hash and its coverage login are set.
fn nearby_config(
    product: Product,
) -> Result<Option<(nearby::KeyHash, tokio_postgres::Config)>, &'static str> {
    let (hash, database) = match product {
        Product::Bhive => ("H4_BHIVE_KEY_SHA256", "H4_BHIVE_COVERAGE_DATABASE_URL"),
        Product::Recon => ("H4_RECON_KEY_SHA256", "H4_RECON_COVERAGE_DATABASE_URL"),
    };
    match (std::env::var_os(hash), std::env::var_os(database)) {
        (None, None) => Ok(None),
        (Some(value), Some(_)) => Ok(Some((
            value
                .to_str()
                .and_then(nearby::KeyHash::from_hex)
                .ok_or("product key hash must be 64 hex characters")?,
            local_database(database)?,
        ))),
        _ => Err("a nearby route needs both its key hash and its coverage database"),
    }
}

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    if std::env::var("H4_ENABLE_LOCAL_INGEST").as_deref() != Ok("1") {
        println!("H4 ingestion disabled. No API is listening.");
        return Ok(());
    }
    if std::env::var("H4_ENV").as_deref() != Ok("local") {
        return Err("local mode required");
    }
    let directory =
        PathBuf::from(std::env::var_os("H4_LOCAL_DIR").ok_or("missing fixture directory")?)
            .canonicalize()
            .map_err(|_| "invalid fixture directory")?;
    // Local only: both services must be on this machine, because neither connection is encrypted.
    let issuer = std::env::var("H4_AUTH_ISSUER").map_err(|_| "missing auth issuer")?;
    let issuer_port = issuer.strip_prefix("http://127.0.0.1:");
    if issuer_port.and_then(|p| p.parse::<u16>().ok()).is_none() {
        return Err("auth issuer must be http://127.0.0.1:<port>");
    }
    let database = local_database("H4_DATABASE_URL")?;
    let port = port()?;
    let (bhive, recon) = (
        nearby_config(Product::Bhive)?,
        nearby_config(Product::Recon)?,
    );
    if let (Some((a, _)), Some((b, _))) = (&bhive, &recon)
        && a.same(b)
    {
        return Err("each product needs its own key");
    }
    let url = format!("unix://{}", directory.join("redis.sock").display());
    let store = h4_adapters::LiveStore::connect(&url, 60).map_err(|error| match error {
        h4_adapters::Error::EvictionEnabled => "Redis must use maxmemory-policy noeviction",
        _ => "local Redis unavailable",
    })?;
    revocation::start(database.clone(), url.clone())?;
    let keys = Keys::new(issuer);
    let readiness = health::start(database.clone(), url.clone(), keys.clone())?;
    let gate = Gate::new(keys);
    let state = Arc::new(Mutex::new(Service {
        gate: gate.clone(),
        directory: Directory::new(database.clone()),
        store,
        limits: Default::default(),
    }));
    let mut app = Router::new();
    for product in [Product::Bhive, Product::Recon] {
        app = app.route(
            location_path(product),
            post({
                let gate = gate.clone();
                move |State(state): State<Shared>, request: Request| {
                    handle(gate.clone(), product, state, request)
                }
            }),
        );
    }
    let mut app = app
        .with_state(state)
        .route("/healthz", get(|| async { health(true) }))
        .route(
            "/readyz",
            get(move || async move { health(readiness.ready()) }),
        );
    for (product, config) in [(Product::Bhive, bhive), (Product::Recon, recon)] {
        let Some((key, coverage)) = config else {
            continue;
        };
        let route = Arc::new(nearby::Route {
            key,
            limits: Default::default(),
            search: Arc::new(Mutex::new(nearby::Search {
                product,
                coverage: Coverage::new(coverage, product),
                directory: Directory::new(database.clone()),
                store: h4_adapters::LiveStore::connect(&url, 60)
                    .map_err(|_| "local Redis unavailable")?,
            })),
        });
        app = app.route(
            nearby_path(product),
            post(move |request: Request| handle_nearby(route.clone(), request)),
        );
    }
    let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(
        directory.join("cert.pem"),
        directory.join("key.pem"),
    )
    .await
    .map_err(|_| "invalid TLS configuration")?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|_| "bind failed")?;
    // Registered before the address is announced, so a supervisor's signal is never missed.
    let stop = stop_signal()?;
    let handle = axum_server::Handle::new();
    let stopping = handle.clone();
    tokio::spawn(async move {
        stop.await;
        // No new connections; requests already running get this long to finish.
        stopping.graceful_shutdown(Some(Duration::from_secs(10)));
    });
    println!(
        "https://{}",
        listener.local_addr().map_err(|_| "address failed")?
    );
    listener
        .set_nonblocking(true)
        .map_err(|_| "listener failed")?;
    axum_server::from_tcp_rustls(listener, tls)
        .map_err(|_| "listener failed")?
        .handle(handle)
        .serve(app.into_make_service())
        .await
        .map_err(|_| "server failed")
}
