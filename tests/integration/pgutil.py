"""Shared helpers for PostgreSQL/PostGIS integration tests (local disposable databases only)."""
import os
import pathlib
import uuid
from typing import LiteralString, cast

import pytest

psycopg = pytest.importorskip("psycopg")

ROOT = pathlib.Path(__file__).resolve().parents[2]
ADMIN_URL = os.getenv(
    "H4_TEST_ADMIN_URL", "postgresql://h4_admin:h4_local_dev_only@127.0.0.1:55432/postgres"
)
MIGRATIONS = sorted((ROOT / "supabase" / "migrations").glob("*.sql"))
ROLLBACKS = sorted((ROOT / "supabase" / "rollbacks").glob("*.down.sql"), reverse=True)
BOOTSTRAP = ROOT / "tests" / "sql" / "bootstrap_supabase_roles.sql"
AUTH_TABLES = ROOT / "tests" / "sql" / "auth_tables.sql"


def require_services() -> bool:
    """CI sets H4_REQUIRE_SERVICES=1 so an unreachable PostgreSQL/Redis fails the run instead of skipping the tests."""
    return os.getenv("H4_REQUIRE_SERVICES") == "1"


def run_script(conn, path):
    """Execute a trusted, repository-owned SQL file (psycopg types queries as LiteralString)."""
    conn.execute(cast(LiteralString, path.read_text()))


def create_database(prefix):
    """Create a disposable database with a Supabase-like search_path; return (admin_conn, name, url)."""
    name = f"{prefix}_{uuid.uuid4().hex[:8]}"
    try:
        admin = psycopg.connect(ADMIN_URL, autocommit=True, connect_timeout=3)
    except psycopg.OperationalError as exc:
        if require_services():
            raise  # CI: a missing service is a failure, never a skip
        pytest.skip(f"local PostGIS unavailable: {exc}")
    admin.execute(f'create database "{name}"')
    admin.execute(f'alter database "{name}" set search_path = public, extensions')
    return admin, name, ADMIN_URL.rsplit("/", 1)[0] + "/" + name


def apply_migrations(url, bootstrap=True):
    """Apply all migrations; bootstrap=False tests plain PostgreSQL without Supabase's anon/authenticated roles."""
    with psycopg.connect(url, autocommit=True) as conn:
        if bootstrap:
            run_script(conn, BOOTSTRAP)
        run_script(conn, AUTH_TABLES)
        for path in MIGRATIONS:
            run_script(conn, path)


def drop_database(admin, name):
    admin.execute(f'drop database "{name}" with (force)')
    admin.close()


def as_role(url, role, sql, params=None):
    """Run sql as `role` in a rolled-back transaction; return (rows, error-class-name)."""
    with psycopg.connect(url) as conn:
        try:
            conn.execute(f'set local role "{role}"')
            cur = conn.execute(sql, params)
            rows = cur.fetchall() if cur.description else []
            return rows, None
        except psycopg.Error as exc:
            return None, type(exc).__name__
        finally:
            conn.rollback()
