"""Typed product-scoped live location contracts."""
from datetime import UTC, datetime
from enum import StrEnum
from math import isfinite

from pydantic import BaseModel, Field, field_validator


class Product(StrEnum):
    BHIVE = "BHIVE"
    RECON = "RECON"


class Coordinates(BaseModel):
    lat: float = Field(ge=-90, le=90)
    lng: float = Field(ge=-180, le=180)

    @field_validator("lat", "lng")
    @classmethod
    def finite(cls, value: float) -> float:
        if not isfinite(value):
            raise ValueError("coordinates must be finite")
        return value


class LocationUpdate(BaseModel):
    product: Product
    provider_id: str = Field(min_length=1, max_length=128)
    position: Coordinates
    observed_at: datetime
    accuracy_m: float = Field(ge=0, le=10000)

    @field_validator("observed_at")
    @classmethod
    def aware(cls, value: datetime) -> datetime:
        if value.tzinfo is None or value.utcoffset() is None:
            raise ValueError("observed_at must contain a timezone")
        return value.astimezone(UTC)


class NearbyProvider(BaseModel):
    provider_id: str
    product: Product
    position: Coordinates
    observed_at: datetime
    distance_km: float
