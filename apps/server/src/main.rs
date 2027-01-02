mod config;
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
use config::{Config, Listener};
use h4_adapters::{Coverage, Directory};
use h4_contracts::{
    AUTHORIZATION_PREFIX, CACHE_CONTROL, CONTENT_TYPE, LocationAccepted, LocationError,
    LocationRefused, MAX_BODY_BYTES, MAX_TOKEN_BYTES, NearbyError, NearbyResponse,
    REQUEST_ID_HEADER, RETRY_AFTER_SECONDS, location_path, nearby_path,
};
use h4_core::Product;
use hyper_util::rt::TokioTimer;
use ingest::{Gate, Service};
use keys::Keys;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, Semaphore};

type Shared = Arc<Mutex<Service>>;

/// How long a hosted connection may wait between requests, or take to send one. Longer than a platform proxy
/// keeps an idle connection, so the server is not the one to close a connection about to be reused.
const PROXY_IDLE: Duration = Duration::from_secs(125);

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

#[tokio::main]
async fn main() -> Result<(), &'static str> {
    let enabled = |name| std::env::var(name).as_deref() == Ok("1");
    if !enabled("H4_ENABLE_INGEST") && !enabled("H4_ENABLE_LOCAL_INGEST") {
        println!("H4 ingestion disabled. No API is listening.");
        return Ok(());
    }
    // The issuer client, Redis and this listener take the process's TLS provider.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let config = Config::read(&|name| std::env::var(name).ok())?;
    let (url, database) = (config.redis_url, config.database);
    let store = h4_adapters::LiveStore::connect(&url, 60).map_err(|error| match error {
        h4_adapters::Error::EvictionEnabled => "Redis must use maxmemory-policy noeviction",
        _ => "Redis unavailable",
    })?;
    revocation::start(database.clone(), url.clone())?;
    let keys = Keys::new(config.issuer, config.issuer_authority)?;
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
    for config::Nearby {
        product,
        key,
        coverage,
    } in config.nearby
    {
        let route = Arc::new(nearby::Route {
            key,
            limits: Default::default(),
            search: Arc::new(Mutex::new(nearby::Search {
                product,
                coverage: Coverage::new(coverage, product),
                directory: Directory::new(database.clone()),
                store: h4_adapters::LiveStore::connect(&url, 60)
                    .map_err(|_| "Redis unavailable")?,
            })),
        });
        app = app.route(
            nearby_path(product),
            post(move |request: Request| handle_nearby(route.clone(), request)),
        );
    }
    // Registered before the address is announced, so a supervisor's signal is never missed.
    let stop = stop_signal()?;
    let handle = axum_server::Handle::new();
    let stopping = handle.clone();
    tokio::spawn(async move {
        stop.await;
        // No new connections; requests already running get this long to finish.
        stopping.graceful_shutdown(Some(Duration::from_secs(10)));
    });
    match config.listener {
        Listener::Tls { port, directory } => {
            let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(
                directory.join("cert.pem"),
                directory.join("key.pem"),
            )
            .await
            .map_err(|_| "invalid TLS configuration")?;
            let listener = bind(([127, 0, 0, 1], port).into(), "https")?;
            axum_server::from_tcp_rustls(listener, tls)
                .map_err(|_| "listener failed")?
                .handle(handle)
                .serve(app.into_make_service())
                .await
        }
        Listener::Proxied { address } => {
            let mut server =
                axum_server::from_tcp(bind(address, "http")?).map_err(|_| "listener failed")?;
            // The proxy speaks HTTP/1.1. Detecting the version would wait on a silent peer for ever.
            let http = server.http_builder();
            *http = http.clone().http1_only();
            http.http1()
                .timer(TokioTimer::new())
                .header_read_timeout(PROXY_IDLE);
            server.handle(handle).serve(app.into_make_service()).await
        }
    }
    .map_err(|_| "server failed")
}

/// Binds and announces the address.
fn bind(
    address: std::net::SocketAddr,
    scheme: &str,
) -> Result<std::net::TcpListener, &'static str> {
    let listener = std::net::TcpListener::bind(address).map_err(|_| "bind failed")?;
    listener
        .set_nonblocking(true)
        .map_err(|_| "listener failed")?;
    println!(
        "{scheme}://{}",
        listener.local_addr().map_err(|_| "address failed")?
    );
    Ok(listener)
}
