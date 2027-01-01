"""H3 resolution policy. Resolution 9 is an initial hypothesis, not a verified universal setting."""
import os

H3_POLICY_VERSION = "h3-v4-res9-2026-10"
DEFAULT_RESOLUTION = 9
# Live-index resolutions this policy allows. 0..15 is valid H3; outside this band cells are either
# too coarse to prune candidates or too fine to be useful for moving providers.
MIN_LIVE_RESOLUTION = 5
MAX_LIVE_RESOLUTION = 11


def validate_resolution(resolution: int) -> int:
    if isinstance(resolution, bool) or not isinstance(resolution, int):
        raise TypeError("H3 resolution must be an integer")
    if not MIN_LIVE_RESOLUTION <= resolution <= MAX_LIVE_RESOLUTION:
        raise ValueError(
            f"H3 resolution must be {MIN_LIVE_RESOLUTION}..{MAX_LIVE_RESOLUTION} for the live index"
        )
    return resolution


def configured_resolution() -> int:
    """Resolution from H4_H3_RESOLUTION, else the default. Invalid values fail loudly, never fall back."""
    raw = os.getenv("H4_H3_RESOLUTION")
    if raw is None or raw == "":
        return DEFAULT_RESOLUTION
    try:
        value = int(raw)
    except ValueError as exc:
        raise ValueError("H4_H3_RESOLUTION must be an integer") from exc
    return validate_resolution(value)
