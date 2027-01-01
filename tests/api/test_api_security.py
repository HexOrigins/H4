"""Fail-closed development API, request IDs, safe DTOs, redacted logs and cross-product isolation."""
import io
import json
import logging
import subprocess
import sys
from datetime import UTC, datetime, timedelta

import pytest
from fastapi.testclient import TestClient

from h4.api import DevApiMisconfigured, create_app, load_settings
from h4.geo.models import Product
from h4.location.redis_store import LocationStoreUnavailable
from h4.location.store import MemoryLocationStore
from h4.obs import REDACTED, JsonFormatter, log_event, redact

LOCAL = {"H4_ENV": "local", "H4_ENABLE_DEV_API": "1"}
LAT, LNG = 26.987654, -80.123456  # distinctive values: must never appear in logs or error bodies


def now_iso(offset_s=0):
    return (datetime.now(UTC) + timedelta(seconds=offset_s)).isoformat()


def loc(product="BHIVE", provider="synthetic-001", lat=LAT, lng=LNG, offset_s=-1, accuracy=8.0):
    return {"product": product, "provider_id": provider, "lat": lat, "lng": lng,
            "observed_at": now_iso(offset_s), "accuracy_m": accuracy}


def nearby(product="BHIVE", lat=LAT, lng=LNG, radius_km=5):
    return {"product": product, "lat": lat, "lng": lng, "radius_km": radius_km}


@pytest.fixture
def client():
    return TestClient(create_app(LOCAL, store=MemoryLocationStore()), raise_server_exceptions=False)


@pytest.fixture
def log_stream():
    stream, handler, logger = io.StringIO(), logging.StreamHandler(io.StringIO()), logging.getLogger("h4")
    handler = logging.StreamHandler(stream)
    handler.setFormatter(JsonFormatter())
    logger.addHandler(handler)
    yield stream
    logger.removeHandler(handler)


# -- fail closed -------------------------------------------------------------------------------------------
@pytest.mark.parametrize("env", [{}, {"H4_ENV": "local"}, {"H4_ENV": "local", "H4_ENABLE_DEV_API": "0"},
                                 {"H4_ENV": "production"}, {"H4_ENABLE_DEV_API": "true"},
                                 {"H4_ENV": "local", "H4_ENABLE_DEV_API": "yes"}])
def test_dev_routes_not_mounted_by_default_or_with_loose_flags(env):
    client = TestClient(create_app(env))
    assert client.get("/health").json() == {"status": "ok"}
    assert client.post("/v1/geo/dev/locations", json=loc()).status_code == 404
    assert client.post("/v1/geo/dev/nearby", json=nearby()).status_code == 404
    assert client.get("/v1/geo/dev/nearby").status_code == 404


@pytest.mark.parametrize("env_name", ["", "production", "staging", "prod", "development", "LOCAL", "local "])
def test_enabling_dev_api_outside_local_refuses_to_start(env_name):
    with pytest.raises(DevApiMisconfigured):
        create_app({"H4_ENV": env_name, "H4_ENABLE_DEV_API": "1"})
    with pytest.raises(DevApiMisconfigured):
        load_settings({"H4_ENV": env_name, "H4_ENABLE_DEV_API": "1"})


def test_process_import_fails_when_misconfigured():
    result = subprocess.run([sys.executable, "-c", "import h4.api"], check=False, capture_output=True, text=True, timeout=60,
                            env={"H4_ENV": "production", "H4_ENABLE_DEV_API": "1", "PATH": ""})
    assert result.returncode != 0 and "DevApiMisconfigured" in result.stderr


def test_no_self_documenting_surface():
    client = TestClient(create_app(LOCAL, store=MemoryLocationStore()))
    for path in ("/docs", "/redoc", "/openapi.json"):
        assert client.get(path).status_code == 404


def test_get_nearby_is_gone_so_coordinates_never_ride_in_urls(client):
    assert client.get("/v1/geo/dev/nearby", params={"product": "BHIVE", "lat": LAT, "lng": LNG}).status_code in {404, 405}


# -- DTOs ---------------------------------------------------------------------------------------------------
def test_update_and_nearby_roundtrip_with_safe_dto(client):
    r = client.post("/v1/geo/dev/locations", json=loc())
    assert r.status_code == 200 and r.json()["accepted"] is True
    r = client.post("/v1/geo/dev/nearby", json=nearby())
    body = r.json()
    assert r.status_code == 200 and body["count"] == 1 and set(body) == {"product", "count", "truncated", "providers", "request_id"}
    [provider] = body["providers"]
    assert set(provider) == {"provider_id", "distance_m", "age_s"}
    assert provider["distance_m"] % 10 == 0 and provider["age_s"] >= 0


def test_success_responses_carry_no_coordinate_fields_or_values(client):
    texts = [client.post("/v1/geo/dev/locations", json=loc()).text, client.post("/v1/geo/dev/nearby", json=nearby()).text]
    for text in texts:
        for needle in ("26.98", "80.12", "lat", "lng", "position", "observed_at"):
            assert needle not in text, (needle, text)


def test_error_responses_name_the_field_but_never_echo_the_value(client):
    text = client.post("/v1/geo/dev/nearby", json=nearby(lat=999.123456)).text
    assert "body.lat" in text and "999.12" not in text and "input" not in text


@pytest.mark.parametrize("payload", [
    {**loc(), "user_id": "admin"},  # extra fields (e.g. a smuggled identity) are rejected, not ignored
    {**loc(), "provider_id": "has space"}, {**loc(), "provider_id": ""}, {**loc(), "provider_id": "x" * 129},
    {**loc(), "product": "bhive"}, {**loc(), "product": "OTHER"},
    {**loc(), "lat": 91}, {**loc(), "lng": -181}, {**loc(), "lat": "NaN"}, {**loc(), "accuracy_m": -1},
    {**loc(), "observed_at": "2026-10-21T12:00:00"},  # naive timestamp
])
def test_invalid_update_payloads_are_422_without_echoing_input(client, payload):
    r = client.post("/v1/geo/dev/locations", json=payload)
    assert r.status_code == 422 and r.json()["error"] == "validation_failed"
    assert "input" not in r.text and "has space" not in r.text and "admin" not in r.text


@pytest.mark.parametrize("radius", [0, -1, 100.1, "x"])
def test_invalid_radius_is_422(client, radius):
    assert client.post("/v1/geo/dev/nearby", json=nearby(radius_km=radius)).status_code == 422


@pytest.mark.parametrize(("offset", "reason"), [(-61, "stale"), (6, "future")])
def test_stale_and_future_observations_get_typed_422(client, offset, reason):
    r = client.post("/v1/geo/dev/locations", json=loc(offset_s=offset))
    assert r.status_code == 422 and r.json()["error"] == "observation_rejected" and r.json()["reason"] == reason


def test_poor_accuracy_rejected(client):
    r = client.post("/v1/geo/dev/locations", json=loc(accuracy=500))
    assert r.status_code == 422 and r.json()["reason"] == "poor_accuracy"


def test_latitude_beyond_redis_geo_limit_is_422_not_500():
    class Limited(MemoryLocationStore):
        async def update(self, location):
            from h4.location.redis_store import UnsupportedLatitude
            raise UnsupportedLatitude("x")

    client = TestClient(create_app(LOCAL, store=Limited()), raise_server_exceptions=False)
    r = client.post("/v1/geo/dev/locations", json=loc(lat=89.9))
    assert r.status_code == 422 and r.json()["error"] == "unsupported_latitude"


# -- product isolation ---------------------------------------------------------------------------------------
def test_same_provider_id_in_two_products_never_crosses_over(client):
    client.post("/v1/geo/dev/locations", json=loc("BHIVE", "same-id", 26.5, -80.1))
    client.post("/v1/geo/dev/locations", json=loc("RECON", "same-id", 26.0, -80.4))
    bhive_here = client.post("/v1/geo/dev/nearby", json=nearby("BHIVE", 26.5, -80.1, 2)).json()
    recon_at_bhive = client.post("/v1/geo/dev/nearby", json=nearby("RECON", 26.5, -80.1, 2)).json()
    recon_here = client.post("/v1/geo/dev/nearby", json=nearby("RECON", 26.0, -80.4, 2)).json()
    bhive_at_recon = client.post("/v1/geo/dev/nearby", json=nearby("BHIVE", 26.0, -80.4, 2)).json()
    assert [p["provider_id"] for p in bhive_here["providers"]] == ["same-id"] and bhive_here["product"] == "BHIVE"
    assert recon_at_bhive["count"] == 0 and bhive_at_recon["count"] == 0
    assert [p["provider_id"] for p in recon_here["providers"]] == ["same-id"] and recon_here["product"] == "RECON"


def test_product_comes_only_from_the_request_in_dev_mode_and_is_never_inferred(client):
    client.post("/v1/geo/dev/locations", json=loc("BHIVE", "p1"))
    r = client.post("/v1/geo/dev/nearby", json=nearby("RECON"), headers={"X-Product": "BHIVE", "X-Forwarded-Product": "BHIVE"})
    assert r.json()["count"] == 0  # headers cannot select a product


# -- request IDs ---------------------------------------------------------------------------------------------
def test_request_id_generated_and_echoed(client):
    r = client.get("/health")
    assert len(r.headers["X-Request-ID"]) == 32
    r = client.post("/v1/geo/dev/nearby", json=nearby(), headers={"X-Request-ID": "trace-abc-12345"})
    assert r.headers["X-Request-ID"] == "trace-abc-12345" and r.json()["request_id"] == "trace-abc-12345"


@pytest.mark.parametrize("bad", ["short", "has space in it", "x" * 65, "evil\nheader", "a;b;c;d;e;f;g;h", "<script>alert(1)</script>"])
def test_hostile_request_ids_are_replaced(client, bad):
    try:
        r = client.get("/health", headers={"X-Request-ID": bad})
    except Exception:  # noqa: BLE001  a header the HTTP client itself refuses to send
        return
    assert r.headers["X-Request-ID"] != bad and len(r.headers["X-Request-ID"]) == 32


def test_request_id_present_on_every_error_status(client):
    for r in (client.get("/nope"), client.post("/v1/geo/dev/locations", json={}),
              client.post("/v1/geo/dev/locations", json=loc(offset_s=-300))):
        assert r.headers["X-Request-ID"] == r.json()["request_id"]


def test_store_outage_is_503_without_internal_detail():
    class Down(MemoryLocationStore):
        async def search(self, *a, **k):
            raise LocationStoreUnavailable("redis://user:hunter2@10.0.0.5:6379 refused")

    client = TestClient(create_app(LOCAL, store=Down()), raise_server_exceptions=False)
    r = client.post("/v1/geo/dev/nearby", json=nearby())
    assert r.status_code == 503 and r.json()["error"] == "store_unavailable"
    assert "hunter2" not in r.text and "10.0.0.5" not in r.text and r.headers["X-Request-ID"]


def test_unhandled_error_is_generic_500_with_request_id_and_type_only_log(log_stream):
    class Boom(MemoryLocationStore):
        async def search(self, *a, **k):
            raise RuntimeError("secret token abc and position 26.987654")

    client = TestClient(create_app(LOCAL, store=Boom()), raise_server_exceptions=False)
    r = client.post("/v1/geo/dev/nearby", json=nearby())
    assert r.status_code == 500 and r.json()["error"] == "internal_error" and r.headers["X-Request-ID"]
    assert "secret" not in r.text and "26.98" not in r.text
    logs = log_stream.getvalue()
    assert "RuntimeError" in logs and "secret token" not in logs and "26.987654" not in logs


# -- logging ------------------------------------------------------------------------------------------------
def test_logs_are_json_with_request_ids_and_never_contain_coordinates(client, log_stream):
    client.post("/v1/geo/dev/locations", json=loc(), headers={"X-Request-ID": "req-logging-0001"})
    client.post("/v1/geo/dev/nearby", json=nearby(), headers={"X-Request-ID": "req-logging-0002"})
    client.get("/health?lat=26.987654&lng=-80.123456")
    client.post("/v1/geo/dev/locations", json=loc(lat=999.987654))
    text = log_stream.getvalue()
    lines = [json.loads(line) for line in text.splitlines()]
    assert lines and all({"ts", "level", "event", "request_id"} <= set(line) for line in lines)
    assert {"req-logging-0001", "req-logging-0002"} <= {line["request_id"] for line in lines}
    for needle in ("26.987654", "80.123456", "999.987654", "-80.12"):
        assert needle not in text, needle
    events = {line["event"] for line in lines}
    assert {"location_update", "nearby_query", "request_completed"} <= events


def test_redact_removes_sensitive_keys_recursively():
    out = redact({"lat": 1.5, "Longitude": 2.5, "position": {"x": 1}, "nested": {"api_key": "k", "ok": "fine"},
                  "items": [{"token": "t", "n": 1}], "provider_id": "p1", "Authorization": "Bearer abc"})
    assert out["lat"] == out["Longitude"] == out["position"] == out["Authorization"] == REDACTED
    assert out["nested"] == {"api_key": REDACTED, "ok": "fine"}
    assert out["items"] == [{"token": REDACTED, "n": 1}] and out["provider_id"] == "p1"


def test_log_event_redacts_before_serialization(log_stream):
    log_event(logging.getLogger("h4.test"), logging.INFO, "probe", lat=26.987654, count=3, secret="s3cret")
    line = json.loads(log_stream.getvalue().splitlines()[-1])
    assert line["lat"] == REDACTED and line["secret"] == REDACTED and line["count"] == 3
    assert "26.987654" not in log_stream.getvalue() and "s3cret" not in log_stream.getvalue()


def test_default_store_is_memory_only_when_local_and_no_redis_url():
    app = create_app({"H4_ENV": "local", "H4_ENABLE_DEV_API": "1"})
    assert TestClient(app).post("/v1/geo/dev/nearby", json=nearby()).status_code == 200
    assert Product.BHIVE.value == "BHIVE"


# -- review follow-ups (silent-failure-hunter findings) ---------------------------------------------------------
def test_update_reports_why_it_was_not_accepted(client):
    first = client.post("/v1/geo/dev/locations", json=loc(offset_s=-2)).json()
    assert first["accepted"] is True and first["reason"] is None
    replay = client.post("/v1/geo/dev/locations", json=loc(offset_s=-3)).json()
    assert replay["accepted"] is False and replay["reason"] == "not_newer"


def test_expired_outcome_is_surfaced_not_silently_dropped():
    from h4.location.store import UpdateOutcome

    class Expiring(MemoryLocationStore):
        async def apply(self, location):
            return UpdateOutcome.EXPIRED

    client = TestClient(create_app(LOCAL, store=Expiring()), raise_server_exceptions=False)
    body = client.post("/v1/geo/dev/locations", json=loc()).json()
    assert body["accepted"] is False and body["reason"] == "expired"


def test_truncation_is_reported_to_the_caller():
    client = TestClient(create_app(LOCAL, store=MemoryLocationStore(max_results=2)))
    for i in range(3):
        client.post("/v1/geo/dev/locations", json=loc(provider=f"p-{i}", lat=26.5 + i * 1e-4, lng=-80.1))
    body = client.post("/v1/geo/dev/nearby", json=nearby(lat=26.5, lng=-80.1, radius_km=2)).json()
    assert body["count"] == 2 and body["truncated"] is True
    body = client.post("/v1/geo/dev/nearby", json=nearby(lat=26.5, lng=-80.1, radius_km=2)).json()
    assert body["truncated"] is True
    small = TestClient(create_app(LOCAL, store=MemoryLocationStore()))
    small.post("/v1/geo/dev/locations", json=loc())
    assert small.post("/v1/geo/dev/nearby", json=nearby()).json()["truncated"] is False


def test_server_side_model_errors_are_500_not_a_client_422(log_stream):
    from pydantic import ValidationError

    from h4.geo.models import Coordinates

    class Poisoned(MemoryLocationStore):
        async def search(self, *a, **k):
            Coordinates(lat=999, lng=0)  # a model failing on server-side data, not on the request
            raise ValidationError  # pragma: no cover

    client = TestClient(create_app(LOCAL, store=Poisoned()), raise_server_exceptions=False)
    r = client.post("/v1/geo/dev/nearby", json=nearby())
    assert r.status_code == 500 and r.json()["error"] == "internal_error"
    assert "ValidationError" in log_stream.getvalue()


def test_unhandled_error_log_locates_the_frame_without_the_message(log_stream):
    class Boom(MemoryLocationStore):
        async def search(self, *a, **k):
            raise RuntimeError("position 26.987654 secret")

    client = TestClient(create_app(LOCAL, store=Boom()), raise_server_exceptions=False)
    client.post("/v1/geo/dev/nearby", json=nearby())
    lines = [json.loads(line) for line in log_stream.getvalue().splitlines()]
    [error] = [line for line in lines if line["event"] == "unhandled_error"]
    assert error["exc_type"] == "RuntimeError" and error["where"].endswith(":search:" + error["where"].split(":")[-1])
    assert "26.987654" not in log_stream.getvalue() and "secret" not in log_stream.getvalue()


def test_store_outage_log_names_the_cause_type_only(log_stream):
    class Down(MemoryLocationStore):
        async def search(self, *a, **k):
            try:
                raise ConnectionRefusedError("redis://user:hunter2@10.0.0.5")
            except ConnectionRefusedError as exc:
                raise LocationStoreUnavailable("down") from exc

    client = TestClient(create_app(LOCAL, store=Down()), raise_server_exceptions=False)
    client.post("/v1/geo/dev/nearby", json=nearby())
    text = log_stream.getvalue()
    assert '"cause":"ConnectionRefusedError"' in text and "hunter2" not in text and "10.0.0.5" not in text


def test_request_id_pattern_rejects_trailing_newline():
    from h4.obs import REQUEST_ID_PATTERN

    assert REQUEST_ID_PATTERN.fullmatch("valid-id-12345")
    assert REQUEST_ID_PATTERN.fullmatch("valid-id-12345\n") is None


def test_http_error_headers_are_preserved(client):
    r = client.post("/health")
    assert r.status_code == 405 and "GET" in r.headers.get("allow", "") and r.json()["error"] == "http_error"


def test_dev_store_uses_the_checked_environ_not_the_process_environment(monkeypatch):
    from h4.api import _dev_store
    from h4.location.redis_store import RedisLocationStore

    monkeypatch.setenv("H4_REDIS_URL", "redis://127.0.0.1:1/0")  # a different value in the real environment
    chosen = _dev_store({"H4_REDIS_URL": "redis://127.0.0.1:59999/0"})
    assert isinstance(chosen, RedisLocationStore)
    assert chosen._r.connection_pool.connection_kwargs["port"] == 59999


def test_health_is_liveness_only_and_documented_as_such():
    from fastapi.routing import APIRoute

    health = next(r for r in create_app({}).routes if isinstance(r, APIRoute) and r.path == "/health")
    assert "Liveness only" in (health.endpoint.__doc__ or "")


# -- redaction hardening -----------------------------------------------------------------------------------------
def test_models_dataclasses_and_unknown_objects_never_leak_through_benign_keys():
    import dataclasses

    from h4.geo.models import Coordinates, LocationUpdate, Product

    @dataclasses.dataclass
    class Carrier:
        lat: float
        note: str

    class Opaque:
        def __repr__(self):
            return "lat=26.987654"

    update = LocationUpdate(product=Product.BHIVE, provider_id="p", position=Coordinates(lat=26.987654, lng=-80.1),
                            observed_at=datetime.now(UTC), accuracy_m=5)
    out = json.dumps(redact({"payload": update, "carrier": Carrier(26.987654, "ok"), "thing": Opaque(),
                             "err": ValueError("26.987654")}))
    assert "26.987654" not in out and "-80.1" not in out
    assert '"provider_id": "p"' in out and "<Opaque>" in out and "<ValueError>" in out and '"note": "ok"' in out


@pytest.mark.parametrize("key", ["api-key", "x-api-key", "X-Api-Key", "apiKey", "auth", "bearer", "session", "sid", "pwd",
                                 "dsn", "redis_url", "redisUrl", "private_key", "signature", "otp", "refresh_token",
                                 "h3_cell", "cell", "geohash", "gps", "address", "bbox", "origin", "destination", "pos",
                                 "userPassword", "latitudeDeg", "pickup_lat", "dropoffLng", "Latitude"])
def test_additional_sensitive_keys_are_redacted(key):
    assert redact({key: "26.987654"})[key] == REDACTED


@pytest.mark.parametrize("key", ["latency_ms", "validation_errors", "endpoint", "platform", "template", "long_running",
                                 "provider_id", "request_id", "radius_km", "result_count", "duration_ms", "status",
                                 "route", "method", "outcome", "truncated", "count", "store", "where", "cause", "env"])
def test_ordinary_diagnostic_keys_are_not_over_redacted(key):
    assert redact({key: "visible"})[key] == "visible"


def test_caller_fields_cannot_overwrite_reserved_log_fields(log_stream):
    """`logger`, `level` and `event` are positional parameters of log_event, so callers cannot even pass them as fields."""
    log_event(logging.getLogger("h4.test"), logging.INFO, "real_event", request_id="forged", ts="forged", count=1)
    line = json.loads(log_stream.getvalue().splitlines()[-1])
    assert line["event"] == "real_event" and line["request_id"] != "forged" and line["logger"] == "h4.test"
    assert line["ts"] != "forged" and line["f_request_id"] == "forged" and line["f_ts"] == "forged" and line["count"] == 1
    with pytest.raises(TypeError):
        log_event(logging.getLogger("h4.test"), logging.INFO, "e", event="forged")  # pyright: ignore[reportCallIssue]


def test_redaction_survives_cycles_and_deep_nesting():
    cyclic: dict = {"a": 1}
    cyclic["self"] = cyclic
    out = redact(cyclic)
    assert out["a"] == 1 and "max-depth" in json.dumps(out)
    deep: dict = {}
    cursor = deep
    for _ in range(50):
        cursor["n"] = {}
        cursor = cursor["n"]
    assert "max-depth" in json.dumps(redact(deep))


def test_exc_location_has_no_message_or_values():
    from h4.obs import exc_location

    try:
        raise RuntimeError("26.987654 secret")
    except RuntimeError as exc:
        where = exc_location(exc)
    assert where.startswith(("tests.api.test_api_security:", "test_api_security:"))
    assert "26.98" not in where and "secret" not in where


# -- Codex review follow-ups -------------------------------------------------------------------------------------
def test_cyclic_and_deep_dataclasses_and_models_are_logged_safely(log_stream):
    import dataclasses

    from pydantic import BaseModel

    @dataclasses.dataclass
    class Node:
        name: str
        child: "Node | None" = None

    cyc = Node("a")
    cyc.child = cyc  # dataclasses.asdict would raise RecursionError on this
    deep = Node("root")
    cursor = deep
    for i in range(60):
        cursor.child = Node(f"n{i}")
        cursor = cursor.child

    class Model(BaseModel):
        label: str
        parent: "Model | None" = None

    model = Model(label="m")
    model.parent = model
    for value in (cyc, deep, model):
        assert "max-depth" in json.dumps(redact({"obj": value}))
    log_event(logging.getLogger("h4.test"), logging.INFO, "cyclic", obj=cyc, other=model, deep=deep)
    line = json.loads(log_stream.getvalue().splitlines()[-1])
    assert line["event"] == "cyclic" and "redaction_failed" not in line


def test_log_event_never_raises_and_never_logs_raw_when_redaction_fails(log_stream):
    class Hostile:
        def __getattr__(self, name):
            raise RuntimeError("hostile 26.987654")

        def __iter__(self):
            raise RuntimeError("hostile 26.987654")

    import dataclasses

    @dataclasses.dataclass
    class Carrier:
        payload: object

        def __post_init__(self):
            pass

    class Exploding(dict):
        def items(self):
            raise RuntimeError("26.987654 exploded")

    log_event(logging.getLogger("h4.test"), logging.INFO, "survives", boom=Exploding(a=1), obj=Hostile(), count=2)
    out = log_stream.getvalue()
    line = json.loads(out.splitlines()[-1])
    assert line["event"] == "survives" and line["redaction_failed"] is True and "count" not in line
    assert "26.987654" not in out and "exploded" not in out


def test_readme_documents_the_real_local_launch_and_post_only_contract():
    import pathlib

    readme = (pathlib.Path(__file__).resolve().parents[2] / "README.md").read_text()
    assert "H4_ENV=local H4_ENABLE_DEV_API=1 uvicorn h4.api:app" in readme
    assert "GET /v1/geo/dev/nearby?" not in readme and "/v1/geo/dev/nearby?" not in readme
    assert "POST` with a JSON body" in readme and "No Redis adapter" not in readme
    assert "Not production ready" in readme or "not production ready" in readme


def test_documented_launch_command_environment_actually_starts_and_the_old_one_refuses():
    from h4.api import create_app as factory

    factory({"H4_ENV": "local", "H4_ENABLE_DEV_API": "1"})  # the README command's environment
    with pytest.raises(DevApiMisconfigured):
        factory({"H4_ENABLE_DEV_API": "1"})  # the old documented command, which Codex noted would now fail
