"""H4 local development API. Authentication is NOT implemented: the dev router is disabled by default and
refuses to start in any environment other than H4_ENV=local. Never deploy it; never use real location data.

Production ingestion and tracking are specified in docs/specs/ and are not built.
"""
import logging
import os
import time
import uuid
from collections.abc import Mapping
from dataclasses import dataclass
from datetime import UTC, datetime
from typing import Any

from fastapi import APIRouter, Depends, FastAPI, HTTPException, Request
from fastapi.exceptions import RequestValidationError
from fastapi.responses import JSONResponse
from starlette.exceptions import HTTPException as StarletteHTTPException

from h4.dto import (
    DevLocationIn,
    DevNearbyIn,
    DevNearbyOut,
    DevProviderOut,
    DevUpdateOut,
)
from h4.geo.models import Coordinates, LocationUpdate
from h4.geo.validation import ObservationRejected, check_observation
from h4.location.redis_store import LocationStoreUnavailable, RedisLocationStore
from h4.location.store import (
    LiveLocationStore,
    MemoryLocationStore,
    UnsupportedLatitude,
    UpdateOutcome,
)
from h4.obs import REQUEST_ID_PATTERN, configure_logging, exc_location, log_event, request_id_var

log = logging.getLogger("h4.api")


class DevApiMisconfigured(RuntimeError):
    """The dev API was enabled outside H4_ENV=local. The process must not start."""


@dataclass(frozen=True)
class Settings:
    env: str
    dev_api_enabled: bool


def load_settings(environ: Mapping[str, str] | None = None) -> Settings:
    environ = os.environ if environ is None else environ
    settings = Settings(env=environ.get("H4_ENV", ""), dev_api_enabled=environ.get("H4_ENABLE_DEV_API") == "1")
    if settings.dev_api_enabled and settings.env != "local":
        raise DevApiMisconfigured("H4_ENABLE_DEV_API=1 is only permitted with H4_ENV=local; refusing to start")
    return settings


def _error(request: Request, status: int, error: str, headers: Mapping[str, str] | None = None,
           **extra: Any) -> JSONResponse:
    body = {"error": error, "request_id": request_id_var.get(), **extra}
    return JSONResponse(body, status_code=status, headers={**(headers or {}), "X-Request-ID": request_id_var.get()})


def _dev_store(environ: Mapping[str, str]) -> LiveLocationStore:
    if environ.get("H4_REDIS_URL"):
        return RedisLocationStore.from_url(environ["H4_REDIS_URL"])  # the value that was checked, not os.environ
    return MemoryLocationStore()  # permitted only because the dev router exists only under H4_ENV=local


def _require_dev(request: Request) -> None:
    if not request.app.state.dev_enabled:  # defense in depth: the router is not mounted when disabled
        raise HTTPException(status_code=404)


def _build_dev_router(store: LiveLocationStore) -> APIRouter:
    router = APIRouter(prefix="/v1/geo/dev", dependencies=[Depends(_require_dev)], tags=["dev-only"])

    @router.post("/locations", response_model=DevUpdateOut)
    async def update_location(body: DevLocationIn) -> DevUpdateOut:
        update = LocationUpdate(product=body.product, provider_id=body.provider_id,
                                position=Coordinates(lat=body.lat, lng=body.lng),
                                observed_at=body.observed_at, accuracy_m=body.accuracy_m)
        check_observation(update)
        outcome = await store.apply(update)
        accepted = outcome is UpdateOutcome.ACCEPTED
        log_event(log, logging.INFO, "location_update", product=body.product.value, provider_id=body.provider_id,
                  outcome=outcome.value)
        return DevUpdateOut(accepted=accepted, reason=None if accepted else outcome.value,
                            request_id=request_id_var.get())

    @router.post("/nearby", response_model=DevNearbyOut)
    async def nearby(body: DevNearbyIn) -> DevNearbyOut:
        now = datetime.now(UTC)
        found = await store.search(body.product, Coordinates(lat=body.lat, lng=body.lng), body.radius_km, now=now)
        providers = [DevProviderOut(provider_id=p.provider_id, distance_m=round(p.distance_km * 100) * 10,
                                    age_s=max(0, int((now - p.observed_at).total_seconds())))
                     for p in found.providers]
        log_event(log, logging.INFO, "nearby_query", product=body.product.value, radius_km=body.radius_km,
                  result_count=len(providers), truncated=found.truncated)
        return DevNearbyOut(product=body.product, count=len(providers), truncated=found.truncated,
                            providers=providers, request_id=request_id_var.get())

    return router


def create_app(environ: Mapping[str, str] | None = None, store: LiveLocationStore | None = None) -> FastAPI:
    environ = os.environ if environ is None else environ
    settings = load_settings(environ)  # raises if the dev API is enabled outside local
    configure_logging()
    app = FastAPI(title="H4 GeoEngine Development API", version="0.2.0", docs_url=None, redoc_url=None,
                  openapi_url=None)  # no self-documenting surface by default
    app.state.dev_enabled = settings.dev_api_enabled

    @app.middleware("http")
    async def request_context(request: Request, call_next):
        supplied = request.headers.get("X-Request-ID", "")
        request_id = supplied if REQUEST_ID_PATTERN.fullmatch(supplied) else uuid.uuid4().hex
        token = request_id_var.set(request_id)
        started = time.perf_counter()
        try:
            try:
                response = await call_next(request)
            except Exception as exc:  # noqa: BLE001  outermost handlers sit outside this middleware; keep the request ID on 500s
                log_event(log, logging.ERROR, "unhandled_error", exc_type=type(exc).__name__,
                          where=exc_location(exc))  # type + innermost frame: findable, never the message or values
                response = _error(request, 500, "internal_error")
            response.headers["X-Request-ID"] = request_id
            route = request.scope.get("route")
            log_event(log, logging.INFO, "request_completed", method=request.method,
                      route=getattr(route, "path", "unmatched"), status=response.status_code,
                      duration_ms=round((time.perf_counter() - started) * 1000, 1))  # never the query string or body
            return response
        finally:
            request_id_var.reset(token)

    @app.exception_handler(RequestValidationError)
    async def _validation(request: Request, exc: RequestValidationError) -> JSONResponse:
        fields = [{"loc": ".".join(str(p) for p in e["loc"]), "type": e["type"]} for e in exc.errors()]  # no input echo
        return _error(request, 422, "validation_failed", fields=fields)

    @app.exception_handler(ObservationRejected)
    async def _rejected(request: Request, exc: ObservationRejected) -> JSONResponse:
        return _error(request, 422, "observation_rejected", reason=exc.reason.value)

    @app.exception_handler(UnsupportedLatitude)
    async def _latitude(request: Request, exc: UnsupportedLatitude) -> JSONResponse:
        return _error(request, 422, "unsupported_latitude")

    @app.exception_handler(LocationStoreUnavailable)
    async def _unavailable(request: Request, exc: LocationStoreUnavailable) -> JSONResponse:
        cause = type(exc.__cause__).__name__ if exc.__cause__ else "unknown"
        log_event(log, logging.ERROR, "store_unavailable", cause=cause)
        return _error(request, 503, "store_unavailable")

    @app.exception_handler(StarletteHTTPException)
    async def _http(request: Request, exc: StarletteHTTPException) -> JSONResponse:
        return _error(request, exc.status_code, "not_found" if exc.status_code == 404 else "http_error",
                      headers=exc.headers)  # keep e.g. `Allow` on 405

    @app.exception_handler(Exception)
    async def _unhandled(request: Request, exc: Exception) -> JSONResponse:
        log_event(log, logging.ERROR, "unhandled_error", exc_type=type(exc).__name__, where=exc_location(exc))
        return _error(request, 500, "internal_error")

    @app.get("/health")
    async def health() -> dict[str, str]:
        """Liveness only: says the process is up, NOT that Redis is reachable. Do not use it as a readiness check."""
        return {"status": "ok"}

    if settings.dev_api_enabled:
        dev_store = store or _dev_store(environ)
        app.include_router(_build_dev_router(dev_store))
        log_event(log, logging.WARNING, "dev_api_enabled", env=settings.env, store=type(dev_store).__name__)
    return app


app = create_app()
