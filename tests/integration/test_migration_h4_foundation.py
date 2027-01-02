"""Applies the Supabase migrations to a disposable local PostGIS database and checks the access model.

Requires `docker compose -f docker/compose.dev.yml up -d`. Skips (never silently passes) if unreachable.
"""
import psycopg
import pytest
from pgutil import MIGRATIONS, ROOT, as_role, run_script

SQUARE = (
    "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((-80.2 26.0,-80.0 26.0,-80.0 26.2,-80.2 26.2,-80.2 26.0)))')"
)


def test_migration_is_reapplicable(db_url):
    with psycopg.connect(db_url, autocommit=True) as conn:
        for path in MIGRATIONS:
            run_script(conn, path)


def test_schemas_and_postgis_location(db_url):
    with psycopg.connect(db_url) as conn:
        schemas = {r[0] for r in conn.execute(
            "select nspname from pg_namespace where nspname in ('h4','bhive','recon')")}
        assert schemas == {"h4", "bhive", "recon"}
        assert conn.execute(
            "select n.nspname from pg_extension e join pg_namespace n on n.oid = e.extnamespace "
            "where e.extname = 'postgis'").fetchone()[0] == "extensions"
        assert conn.execute(
            "select count(*) from pg_tables where schemaname = 'public' "
            "and tablename in ('geo_markets','geo_service_areas','geo_market_cells','geo_location_events')"
        ).fetchone()[0] == 0
        assert {f"{r[0]}.{r[1]}" for r in conn.execute(
            "select schemaname, tablename from pg_tables where schemaname in ('bhive','recon')")} == {
            f"{s}.h4_{t}" for s in ("bhive", "recon") for t in ("providers", "duty_sessions", "location_consents")}


@pytest.mark.parametrize("role", ["anon", "authenticated", "bhive_backend", "recon_backend", "h4_maintenance"])
def test_other_roles_cannot_read_h4(db_url, role):
    rows, err = as_role(db_url, role, "select * from h4.geo_markets")
    assert err == "InsufficientPrivilege", (role, rows, err)


def test_product_schemas_are_mutually_isolated(db_url):
    _, err = as_role(db_url, "bhive_backend", "select 1 from pg_tables limit 1")
    assert err is None  # catalog access is normal; table access is what must be denied
    with psycopg.connect(db_url, autocommit=True) as conn:
        conn.execute("create table recon.t_probe (x int)")
    _, err = as_role(db_url, "bhive_backend", "select * from recon.t_probe")
    assert err == "InsufficientPrivilege"
    _, err = as_role(db_url, "recon_backend", "select * from bhive.nonexistent")
    assert err in {"InsufficientPrivilege", "UndefinedTable"}


def test_same_market_id_in_two_products_and_cross_product_fk(db_url):
    with psycopg.connect(db_url) as conn:
        for product in ("BHIVE", "RECON"):
            conn.execute("insert into h4.geo_markets (product_id, id, name, timezone) values (%s,'shared-id','m','UTC')",
                         (product,))
        conn.execute(f"insert into h4.geo_service_areas (product_id, market_id, area) values ('RECON','shared-id',{SQUARE})")
        with pytest.raises(psycopg.errors.ForeignKeyViolation):
            conn.execute(f"insert into h4.geo_service_areas (product_id, market_id, area) values ('RECON','missing',{SQUARE})")
        conn.rollback()


CELL = "insert into h4.geo_market_cells (product_id,market_id,resolution,h3_cell) values "
BOWTIE = "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((0 0,1 1,1 0,0 1,0 0)))')"


@pytest.mark.parametrize(("sql", "expected"), [
    ("insert into h4.geo_markets (product_id,id,name,timezone) values ('OTHER','m1','m','UTC')",
     "ForeignKeyViolation"),
    (CELL + "('BHIVE','m','9','ZZZ')", "CheckViolation"),
    (CELL + "('BHIVE','m','16','892a1072b4bffff')", "CheckViolation"),
    ("insert into h4.geo_service_areas (product_id,market_id,area) values ('BHIVE','m'," + BOWTIE + ")",
     "CheckViolation"),
])
def test_constraints_reject_bad_rows(db_url, sql, expected):
    with psycopg.connect(db_url) as conn:
        with pytest.raises(psycopg.Error) as info:
            conn.execute(sql)
        assert type(info.value).__name__ == expected
        conn.rollback()


def test_no_unindexed_foreign_keys(db_url):
    with psycopg.connect(db_url) as conn:
        rows = conn.execute("""
            select c.conrelid::regclass::text, a.attname
            from pg_constraint c join pg_attribute a on a.attrelid = c.conrelid and a.attnum = any(c.conkey)
            where c.contype = 'f' and c.connamespace = 'h4'::regnamespace
              and not exists (select 1 from pg_index i where i.indrelid = c.conrelid and a.attnum = any(i.indkey))
        """).fetchall()
        assert rows == []


def test_rls_enabled_on_all_h4_tables(db_url):
    with psycopg.connect(db_url) as conn:
        rows = conn.execute("select relname from pg_class where relnamespace = 'h4'::regnamespace "
                            "and relkind = 'r' and not relrowsecurity").fetchall()
        assert rows == []


def test_spatial_index_is_usable_for_coverage_queries(db_url):
    with psycopg.connect(db_url) as conn:
        conn.execute("set local enable_seqscan = off")
        plan = "\n".join(r[0] for r in conn.execute(
            "explain select id from h4.geo_service_areas "
            "where st_covers(area, ST_GeogFromText('SRID=4326;POINT(-80.1 26.1)'))"))
        assert "geo_service_areas_area_gix" in plan, plan


def test_application_schemas_not_exposed_in_data_api_config():
    config = (ROOT / "supabase" / "config.toml").read_text()
    api = config.split("[api]", 1)[1].split("\n[", 1)[0]
    exposed = next(line for line in api.splitlines() if line.startswith("schemas"))
    assert not any(name in exposed for name in ("h4", "bhive", "recon")), exposed


@pytest.mark.parametrize("role", ["anon", "authenticated"])
def test_api_roles_hold_no_direct_object_grants(db_url, role):
    """Guards against global default privileges (as on Supabase) leaving direct grants on new objects."""
    with psycopg.connect(db_url) as conn:
        for table in ("products", "geo_markets", "geo_service_areas", "geo_market_cells", "geo_location_events"):
            for priv in ("select", "insert", "update", "delete"):
                assert not conn.execute("select has_table_privilege(%s, %s, %s)",
                                        (role, f"h4.{table}", priv)).fetchone()[0], (role, table, priv)
        for seq in ("geo_service_areas_id_seq", "geo_location_events_id_seq"):
            assert not conn.execute("select has_sequence_privilege(%s, %s, 'usage')",
                                    (role, f"h4.{seq}")).fetchone()[0], (role, seq)
        assert not conn.execute(
            "select has_function_privilege(%s, 'h4.purge_expired_location_events(interval)', 'execute')",
            (role,)).fetchone()[0]


@pytest.mark.parametrize("zone", ["America/New_York", "UTC", "Pacific/Fiji", "Europe/London"])
def test_valid_iana_time_zones_accepted(db_url, zone):
    with psycopg.connect(db_url) as conn:
        conn.execute("insert into h4.geo_markets (product_id,id,name,timezone) values ('BHIVE','tz-ok','m',%s)", (zone,))
        conn.rollback()


@pytest.mark.parametrize("zone", ["America/New_Yrok", "america/new_york", "Mars/Olympus", "NotAZone", "   "])
def test_invalid_time_zones_rejected_on_insert_and_update(db_url, zone):
    with psycopg.connect(db_url) as conn:
        with pytest.raises(psycopg.Error) as info:
            conn.execute("insert into h4.geo_markets (product_id,id,name,timezone) values ('BHIVE','tz-bad','m',%s)",
                         (zone,))
        assert type(info.value).__name__ in {"InvalidParameterValue", "CheckViolation"}
        conn.rollback()
        conn.execute("insert into h4.geo_markets (product_id,id,name,timezone) values ('BHIVE','tz-upd','m','UTC')")
        with pytest.raises(psycopg.errors.InvalidParameterValue):
            conn.execute("update h4.geo_markets set timezone = %s where id = 'tz-upd'", (zone,))
        conn.rollback()


def test_temporary_types_cannot_run_a_backends_code_inside_the_definer_trigger(db_url):
    """PostgreSQL resolves an unqualified type name in the caller's temporary schema first, whatever search_path says."""
    with psycopg.connect(db_url) as conn:
        conn.execute("set local role bhive_backend")
        conn.execute("create function pg_temp.trap(text) returns boolean language plpgsql as "
                     "$$ begin raise exception 'ran as %', current_user; end $$")
        for name in ("jsonb", "uuid"):
            conn.execute(f"create domain pg_temp.{name} as pg_catalog.text check (pg_temp.trap(value))")
        conn.execute("insert into bhive.h4_providers (user_id, provider_ref) "
                     "values (pg_catalog.gen_random_uuid(), 'trap')")
        conn.rollback()
