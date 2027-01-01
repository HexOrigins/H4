"""Structured JSON logging with request IDs. Precise locations and secrets must never appear in ordinary logs.

Redaction is KEY-based: a value under a sensitive key name is replaced before anything is serialized, objects of unknown
type are logged by type name only, and models/dataclasses are expanded so their field names are checked too. Redaction
cannot recognise a raw coordinate stored under an innocent key name, so callers must log identifiers and outcomes, not positions.
"""
import contextvars
import dataclasses
import json
import logging
import re
from collections.abc import Mapping
from datetime import UTC, date, datetime
from enum import Enum
from typing import Any
from uuid import UUID

from pydantic import BaseModel

request_id_var: contextvars.ContextVar[str] = contextvars.ContextVar("h4_request_id", default="-")

REQUEST_ID_PATTERN = re.compile(r"[A-Za-z0-9._-]{8,64}")  # use fullmatch: `$` would accept a trailing newline
REDACTED = "[redacted]"
MAX_DEPTH = 8
_RESERVED = frozenset({"ts", "level", "logger", "event", "request_id"})

# Whole-word matches (keys are split on non-alphanumerics and camelCase), so `latency_ms` or `endpoint` are NOT redacted
# but `lat`, `h3_cell`, `x-api-key` and `redisUrl` are.
_SENSITIVE_TOKENS = frozenset({
    "lat", "lng", "lon", "latlng", "coord", "coords", "pos", "position", "positions", "loc", "location", "locations",
    "geo", "geom", "geometry", "geohash", "h3", "cell", "cells", "point", "points", "gps", "address", "bbox",
    "origin", "destination",
    "token", "secret", "password", "passwd", "pwd", "authorization", "auth", "bearer", "cookie", "cookies",
    "apikey", "key", "keys", "credential", "credentials", "jwt", "session", "sid", "dsn", "url", "uri", "private",
    "signature", "otp", "refresh",
})
# Unambiguous long fragments are also matched as substrings, to catch compounds like `userPassword` or `latitudeDeg`.
_SENSITIVE_SUBSTRINGS = ("latitude", "longitude", "coordinate", "password", "passwd", "secret", "token",
                         "authorization", "apikey", "credential", "geohash", "latlng", "cookie")


def _is_sensitive(key: str) -> bool:
    lowered = key.lower()
    if any(fragment in lowered for fragment in _SENSITIVE_SUBSTRINGS):
        return True
    spaced = re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", key).lower()
    return not _SENSITIVE_TOKENS.isdisjoint(t for t in re.split(r"[^a-z0-9]+", spaced) if t)


def redact(value: Any, _depth: int = 0) -> Any:
    """Return a JSON-safe copy in which every value under a sensitive key is replaced."""
    if _depth > MAX_DEPTH:
        return "[max-depth]"
    # Expand fields one level at a time through redact() itself, so the depth cap and key checks apply at every level.
    # (model_dump()/asdict() recurse internally and would blow the stack on a cyclic object before the cap could act.)
    if isinstance(value, BaseModel):
        return redact({name: getattr(value, name, None) for name in type(value).model_fields}, _depth + 1)
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return redact({f.name: getattr(value, f.name, None) for f in dataclasses.fields(value)}, _depth + 1)
    if isinstance(value, Mapping):
        return {str(k): (REDACTED if _is_sensitive(str(k)) else redact(v, _depth + 1)) for k, v in value.items()}
    if isinstance(value, list | tuple | set | frozenset):
        return [redact(v, _depth + 1) for v in value]
    if value is None or isinstance(value, str | int | float | bool):
        return value
    if isinstance(value, datetime | date | UUID):
        return str(value)
    if isinstance(value, Enum):
        return str(value.value)
    return f"<{type(value).__name__}>"  # unknown objects are never serialized (their repr could hold anything)


def exc_location(exc: BaseException) -> str:
    """Innermost frame of an exception as `module:function:line`: enough to find the bug, never its message or values."""
    tb = exc.__traceback__
    if tb is None:
        return "unknown"
    while tb.tb_next is not None:
        tb = tb.tb_next
    return f"{tb.tb_frame.f_globals.get('__name__', '?')}:{tb.tb_frame.f_code.co_name}:{tb.tb_lineno}"


class JsonFormatter(logging.Formatter):
    def format(self, record: logging.LogRecord) -> str:
        payload: dict[str, Any] = {
            "ts": datetime.now(UTC).isoformat(timespec="milliseconds"),
            "level": record.levelname,
            "logger": record.name,
            "event": record.getMessage(),
            "request_id": request_id_var.get(),
        }
        for key, value in getattr(record, "h4_fields", {}).items():
            payload[f"f_{key}" if key in _RESERVED else key] = value  # caller fields cannot overwrite reserved ones
        if record.exc_info and record.exc_info[0] is not None:
            payload["exc_type"] = record.exc_info[0].__name__  # type only: messages and tracebacks may hold data
        return json.dumps(payload, default=str, separators=(",", ":"))


def log_event(logger: logging.Logger, level: int, event: str, **fields: Any) -> None:
    """Log an event. Logging must never break or mask the operation it describes, and must never emit unredacted data:
    if redaction itself fails, the fields are dropped (fail closed) and the failure is flagged."""
    try:
        safe = redact(fields)
    except Exception:  # noqa: BLE001  RecursionError, hostile __getattr__, ...: drop the data, never log it raw
        safe = {"redaction_failed": True}
    logger.log(level, event, extra={"h4_fields": safe})


def configure_logging(level: int = logging.INFO) -> None:
    root = logging.getLogger("h4")
    root.setLevel(level)
    if not any(isinstance(h.formatter, JsonFormatter) for h in root.handlers):
        handler = logging.StreamHandler()
        handler.setFormatter(JsonFormatter())
        root.addHandler(handler)
    root.propagate = False
