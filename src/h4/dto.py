"""Request/response contracts for the local development API. Responses never carry coordinates.

Dev-only. The production contract (authenticated, identity from claims) is specified in docs/specs/.
"""
from datetime import datetime

from pydantic import BaseModel, ConfigDict, Field, field_validator

from h4.geo.models import Product

PROVIDER_ID_PATTERN = r"^[A-Za-z0-9._:-]{1,128}$"


class _Strict(BaseModel):
    model_config = ConfigDict(extra="forbid")  # unknown fields (e.g. a smuggled identity) are rejected


class DevLocationIn(_Strict):
    product: Product
    provider_id: str = Field(pattern=PROVIDER_ID_PATTERN)
    lat: float = Field(ge=-90, le=90)
    lng: float = Field(ge=-180, le=180)
    observed_at: datetime
    accuracy_m: float = Field(ge=0, le=10000)

    @field_validator("observed_at")
    @classmethod
    def _aware(cls, value: datetime) -> datetime:
        if value.tzinfo is None or value.utcoffset() is None:
            raise ValueError("observed_at must include a timezone")
        return value


class DevNearbyIn(_Strict):
    product: Product
    lat: float = Field(ge=-90, le=90)
    lng: float = Field(ge=-180, le=180)
    radius_km: float = Field(gt=0, le=100)


class DevUpdateOut(BaseModel):
    accepted: bool
    reason: str | None = None  # why not accepted: "not_newer" or "expired"
    request_id: str


class DevProviderOut(BaseModel):
    provider_id: str
    distance_m: int  # rounded to 10 m; no coordinates, cell or exact timestamp
    age_s: int


class DevNearbyOut(BaseModel):
    product: Product
    count: int
    truncated: bool  # more matches existed than the store returns
    providers: list[DevProviderOut]
    request_id: str


class ErrorOut(BaseModel):
    error: str
    request_id: str
    reason: str | None = None
    fields: list[dict[str, str]] | None = None
