"""Product-scoped runtime roles, RLS and the maintenance-only purge, on a disposable local database."""
import psycopg
import pytest
from pgutil import as_role

RUNTIME = [("h4_bhive_runtime", "BHIVE", "RECON"), ("h4_recon_runtime", "RECON", "BHIVE")]
H4_TABLES = ["products", "geo_markets", "geo_service_areas", "geo_market_cells", "geo_location_events"]
AREA = "ST_GeogFromText('SRID=4326;MULTIPOLYGON(((-80.2 26.0,-80.0 26.0,-80.0 26.2,-80.2 26.2,-80.2 26.0)))')"
POINT = "ST_GeogFromText('SRID=4326;POINT(-80.1 26.1)')"


@pytest.fixture(scope="module")
def seeded(db_url):
    with psycopg.connect(db_url, autocommit=True) as conn:  # owner connection: configuration is written by the owner
        for product in ("BHIVE", "RECON"):
            conn.execute("insert into h4.geo_markets (product_id,id,name,timezone,enabled) values (%s,'sfl','m','UTC',true)",
                         (product,))
            conn.execute(f"insert into h4.geo_service_areas (product_id,market_id,area,enabled) values (%s,'sfl',{AREA},true)",
                         (product,))
            conn.execute("insert into h4.geo_market_cells (product_id,market_id,resolution,h3_cell) "
                         "values (%s,'sfl',9,'892a1072b4bffff')", (product,))
            for age in ("90 days", "1 hour"):
                conn.execute(
                    "insert into h4.geo_location_events (product_id,provider_ref,occurred_at,recorded_at,location,event_type) "
                    f"values (%s,'p1',now(),now() - %s::interval,{POINT},'arrival')", (product, age))
    return db_url


@pytest.mark.parametrize(("role", "own", "other"), RUNTIME)
@pytest.mark.parametrize("table", H4_TABLES)
def test_runtime_role_sees_only_its_own_product(seeded, role, own, other, table):
    rows, err = as_role(seeded, role, f"select distinct product_id from h4.{table}")
    assert err is None and rows == [(own,)]
    rows, err = as_role(seeded, role, f"select count(*) from h4.{table} where product_id = %s", (other,))
    assert err is None and rows == [(0,)]  # filtered by RLS, not an error that confirms the other product exists


@pytest.mark.parametrize(("role", "own", "other"), RUNTIME)
def test_runtime_role_can_insert_events_only_for_its_product(seeded, role, own, other):
    sql = ("insert into h4.geo_location_events (product_id,provider_ref,occurred_at,location,event_type) "
           f"values (%s,'ins',now(),{POINT},'arrival')")
    _, err = as_role(seeded, role, sql, (own,))
    assert err is None
    _, err = as_role(seeded, role, sql, (other,))
    assert err == "InsufficientPrivilege"  # row-level security WITH CHECK


@pytest.mark.parametrize(("role", "own", "other"), RUNTIME)
@pytest.mark.parametrize("sql", [
    "update h4.geo_location_events set provider_ref = 'x'",
    "delete from h4.geo_location_events",
    "insert into h4.geo_markets (product_id,id,name,timezone) values ('{own}','new','n','UTC')",
    "update h4.geo_markets set enabled = false",
    "delete from h4.geo_markets",
    "insert into h4.geo_service_areas (product_id,market_id,area) values ('{own}','sfl',ST_GeogFromText('SRID=4326;MULTIPOLYGON(((0 0,1 0,1 1,0 1,0 0)))'))",
    "insert into h4.products (product_id) values ('NEWPRODUCT')",
    "truncate h4.geo_location_events",
])
def test_runtime_roles_have_no_update_delete_or_configuration_writes(seeded, role, own, other, sql):
    _, err = as_role(seeded, role, sql.format(own=own))
    assert err == "InsufficientPrivilege"


def test_privilege_matrix_is_exact(seeded):
    with psycopg.connect(seeded) as conn:
        for role, _, _ in RUNTIME:
            for table in H4_TABLES:
                granted = {priv for priv in ("select", "insert", "update", "delete", "truncate", "references", "trigger")
                           if conn.execute("select has_table_privilege(%s, %s, %s)",
                                           (role, f"h4.{table}", priv)).fetchone()[0]}
                assert granted == ({"select", "insert"} if table == "geo_location_events" else {"select"}), (role, table)
        for table in H4_TABLES:
            assert not conn.execute("select has_table_privilege('h4_maintenance', %s, 'select')",
                                    (f"h4.{table}",)).fetchone()[0]


def test_roles_are_plain_nologin_and_old_cross_product_roles_do_not_exist(seeded):
    with psycopg.connect(seeded) as conn:
        rows = conn.execute("select rolname, rolsuper, rolbypassrls, rolcanlogin, rolcreatedb, rolcreaterole "
                            "from pg_roles where rolname in ('h4_bhive_runtime','h4_recon_runtime','h4_maintenance',"
                            "'bhive_backend','recon_backend')").fetchall()
        assert len(rows) == 5 and all(not any(r[1:]) for r in rows)
        assert conn.execute("select count(*) from pg_roles where rolname in ('h4_backend','h4_readonly')"
                            ).fetchone()[0] == 0
        assert conn.execute("select count(*) from pg_auth_members m join pg_roles r on r.oid = m.member "
                            "where r.rolname in ('h4_bhive_runtime','h4_recon_runtime','h4_maintenance')"
                            ).fetchone()[0] == 0  # the runtime roles are not members of anything


def test_runtime_policies_exist_per_product_and_none_is_unconditional(seeded):
    with psycopg.connect(seeded) as conn:
        rows = conn.execute("select tablename, policyname, cmd, roles, qual, with_check from pg_policies "
                            "where schemaname = 'h4'").fetchall()
        assert len(rows) == 2 * (5 + 1)  # select on 5 tables + insert on events, per product
        for _table, name, _cmd, roles, qual, check in rows:
            assert "h4_" in name and len(roles) == 1
            assert "product_id" in (qual or check), name  # every policy is conditioned on product_id


def test_purge_is_maintenance_only_and_cross_product(seeded):
    for role in ("h4_bhive_runtime", "h4_recon_runtime", "bhive_backend", "recon_backend", "anon", "authenticated"):
        _, err = as_role(seeded, role, "select h4.purge_expired_location_events()")
        assert err == "InsufficientPrivilege", role
    _, err = as_role(seeded, "h4_maintenance", "select h4.purge_expired_location_events(interval '1 minute')")
    assert err == "RaiseException"  # window below one day refused
    _, err = as_role(seeded, "h4_maintenance", "select h4.purge_expired_location_events(interval '30 days')")
    assert err is None
    with psycopg.connect(seeded, autocommit=True) as conn:
        conn.execute('set role "h4_maintenance"')
        assert conn.execute("select h4.purge_expired_location_events(interval '30 days')").fetchone()[0] == 2  # one per product
        conn.execute("reset role")
        assert conn.execute("select count(*) from h4.geo_location_events where recorded_at < now() - interval '30 days'"
                            ).fetchone()[0] == 0
        assert conn.execute("select count(*) from h4.geo_location_events").fetchone()[0] >= 2  # recent rows survive


def test_no_h4_function_is_executable_by_public(seeded):
    """PostgreSQL grants EXECUTE on new functions to PUBLIC by default; every h4 function must have it revoked."""
    with psycopg.connect(seeded) as conn:
        rows = conn.execute("""
            select p.proname from pg_proc p join pg_namespace n on n.oid = p.pronamespace
            cross join lateral aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) a
            where n.nspname = 'h4' and a.privilege_type = 'EXECUTE' and a.grantee = 0""").fetchall()
        assert rows == [], rows
        assert conn.execute("select count(*) from pg_proc p join pg_namespace n on n.oid = p.pronamespace "
                            "where n.nspname = 'h4'").fetchone()[0] == 9  # purge, timezone trigger, two query, five authorization
