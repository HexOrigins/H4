import pgutil
import pytest


@pytest.fixture(scope="module")
def db_url():
    admin, name, url = pgutil.create_database("h4_mig")
    # Roles are cluster-wide. Remove roles left by earlier drafts so tests prove what the migrations create.
    admin.execute("drop role if exists h4_backend")
    admin.execute("drop role if exists h4_readonly")
    pgutil.apply_migrations(url)
    yield url
    pgutil.drop_database(admin, name)


# -- Redis fixtures (local container on 127.0.0.1:56379; skip, never silently pass, if unreachable) ----------
import os
import uuid

import pytest_asyncio
import redis.asyncio as aioredis

REDIS_URL = os.getenv("H4_TEST_REDIS_URL", "redis://127.0.0.1:56379/0")


@pytest_asyncio.fixture
async def redis_client():
    client = aioredis.from_url(REDIS_URL, decode_responses=True, socket_timeout=2, socket_connect_timeout=2)
    try:
        await client.ping()
    except Exception as exc:
        await client.aclose()
        if pgutil.require_services():
            raise  # CI: a missing service is a failure, never a skip
        pytest.skip(f"local Redis unavailable: {exc}")
    yield client
    await client.aclose()


@pytest_asyncio.fixture
async def namespace(redis_client):
    ns = f"h4:test:{uuid.uuid4().hex[:10]}"
    yield ns
    keys = [k async for k in redis_client.scan_iter(match=f"{ns}:*", count=500)]
    if keys:
        await redis_client.delete(*keys)
