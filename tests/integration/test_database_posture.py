"""Privileges, roles and row-level security left by the migrations, checked against a freshly migrated disposable database."""
from typing import LiteralString

import psycopg
import pytest
from pgutil import apply_migrations, create_database, drop_database
from psycopg.rows import dict_row

_ROLES = "('h4_bhive_runtime','h4_recon_runtime','h4_maintenance','bhive_backend','recon_backend')"
POSTURE_QUERIES: list[tuple[LiteralString, LiteralString]] = [
    ("schemas", "select nspname from pg_namespace where nspname in ('h4','bhive','recon') order by 1"),
    ("postgis", "select extname, extnamespace::regnamespace::text as schema from pg_extension where extname = 'postgis'"),
    ("rls", "select tablename, rowsecurity from pg_tables where schemaname = 'h4' order by 1"),
    ("policies", "select count(*)::int as n from pg_policies where schemaname = 'h4'"),
    ("roles", f"select rolname, rolsuper, rolbypassrls, rolcanlogin from pg_roles where rolname in {_ROLES} order by 1"),
    (
        "api_roles_schema_usage",
        (
            "select s as schema, has_schema_privilege('anon', s, 'usage') as anon, "
            "has_schema_privilege('authenticated', s, 'usage') as authenticated "
            "from unnest(array['h4','bhive','recon']) s order by 1"
        ),
    ),
    (
        "api_role_table_grants",
        (
            "select count(*)::int as n from information_schema.role_table_grants "
            "where table_schema = 'h4' and grantee in ('anon','authenticated','PUBLIC')"
        ),
    ),
    (
        "public_function_execute",
        (
            "select count(*)::int as n from pg_proc p join pg_namespace n on n.oid = p.pronamespace "
            "cross join lateral aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) a "
            "where n.nspname = 'h4' and a.privilege_type = 'EXECUTE' and a.grantee = 0"
        ),
    ),
    (
        "runtime_privileges",
        (
            "select grantee, table_name, string_agg(privilege_type, ',' order by privilege_type) as privileges "
            "from information_schema.role_table_grants where table_schema = 'h4' "
            "and grantee in ('h4_bhive_runtime','h4_recon_runtime') group by 1, 2 order by 1, 2"
        ),
    ),
    ("products", "select product_id from h4.products order by 1"),
]
_RUNTIME = {"geo_location_events": "INSERT,SELECT", "geo_market_cells": "SELECT", "geo_markets": "SELECT",
            "geo_service_areas": "SELECT", "products": "SELECT"}


def evaluate(results: dict[str, list[dict]]) -> dict[str, str]:
    """Compare query results with the state the migrations must leave behind. Returns {check: 'pass' | 'FAIL: reason'}."""
    out: dict[str, str] = {}

    def check(name: str, ok: bool, why: str) -> None:
        out[name] = "pass" if ok else f"FAIL: {why}"

    get = lambda key: results.get(key)
    check("schemas", [r.get("nspname") for r in get("schemas") or []] == ["bhive", "h4", "recon"], f"got {get('schemas')}")
    check("postgis", get("postgis") == [{"extname": "postgis", "schema": "extensions"}], f"got {get('postgis')}")
    rls = get("rls") or []
    check("rls", [r.get("tablename") for r in rls] == ["geo_location_events", "geo_market_cells", "geo_markets", "geo_service_areas", "products",
                                                          "provider_changes"]
          and all(r.get("rowsecurity") is True for r in rls), f"got {rls}")
    check("policies", get("policies") == [{"n": 12}], f"got {get('policies')}")
    roles = get("roles") or []
    check("roles", len(roles) == 5 and all(r.get("rolsuper") is False and r.get("rolbypassrls") is False and r.get("rolcanlogin") is False
                                          for r in roles), f"got {roles}")
    usage = get("api_roles_schema_usage") or []
    check("api_roles_schema_usage", len(usage) == 3 and all(r.get("anon") is False and r.get("authenticated") is False for r in usage), f"got {usage}")
    check("api_role_table_grants", get("api_role_table_grants") == [{"n": 0}], f"got {get('api_role_table_grants')}")
    check("public_function_execute", get("public_function_execute") == [{"n": 0}], f"got {get('public_function_execute')}")
    privileges = get("runtime_privileges") or []
    expected_priv = {(g, t): p for g in ("h4_bhive_runtime", "h4_recon_runtime") for t, p in _RUNTIME.items()}
    check("runtime_privileges", {(r.get("grantee"), r.get("table_name")): r.get("privileges") for r in privileges} == expected_priv
          and len(privileges) == len(expected_priv), f"got {privileges}")
    check("products", [r.get("product_id") for r in get("products") or []] == ["BHIVE", "RECON"], f"got {get('products')}")
    missing = [name for name, _ in POSTURE_QUERIES if name not in out]
    for name in missing:
        out[name] = "FAIL: not evaluated"
    return out


@pytest.fixture(scope="module")
def migrated():
    admin, name, url = create_database("h4_posture")
    apply_migrations(url)
    yield url
    drop_database(admin, name)


def run_all(url):
    results = {}
    with psycopg.connect(url, autocommit=True) as conn:
        for name, sql in POSTURE_QUERIES:
            with conn.cursor(row_factory=dict_row) as cur:
                results[name] = [dict(r) for r in cur.execute(sql).fetchall()]
    return results


def test_every_posture_query_runs_and_the_migrations_pass_all_checks(migrated):
    outcome = evaluate(run_all(migrated))
    assert set(outcome.values()) == {"pass"}, outcome


def test_the_checks_detect_real_drift_in_the_database(migrated):
    with psycopg.connect(migrated, autocommit=True) as conn:
        conn.execute("grant select on h4.geo_markets to anon")
        conn.execute("grant usage on schema h4 to anon")
        conn.execute("grant delete on h4.geo_location_events to h4_bhive_runtime")
        try:
            outcome = evaluate(run_all(migrated))
        finally:
            conn.execute("revoke select on h4.geo_markets from anon")
            conn.execute("revoke usage on schema h4 from anon")
            conn.execute("revoke delete on h4.geo_location_events from h4_bhive_runtime")
    assert outcome["api_role_table_grants"].startswith("FAIL") and outcome["api_roles_schema_usage"].startswith("FAIL")
    assert outcome["runtime_privileges"].startswith("FAIL")
    assert evaluate(run_all(migrated))["runtime_privileges"] == "pass"  # restored
