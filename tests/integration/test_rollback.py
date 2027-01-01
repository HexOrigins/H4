"""Rollback script check. Separate module: roles are cluster-wide, so this must not share a live test DB."""
import psycopg
from pgutil import (
    MIGRATIONS,
    ROLLBACKS,
    apply_migrations,
    create_database,
    drop_database,
    run_script,
)


def test_rollbacks_restore_clean_state_and_migrations_reapply():
    admin, name, url = create_database("h4_rb")
    try:
        apply_migrations(url)
        with psycopg.connect(url, autocommit=True) as conn:
            for path in ROLLBACKS:  # newest first
                run_script(conn, path)
            assert conn.execute("select count(*) from pg_namespace where nspname in ('h4','bhive','recon')"
                                ).fetchone()[0] == 0
            assert conn.execute("select count(*) from pg_roles where rolname in "
                                "('h4_bhive_runtime','h4_recon_runtime','h4_maintenance','bhive_backend','recon_backend')").fetchone()[0] == 0
            assert conn.execute("select count(*) from pg_extension where extname = 'postgis'").fetchone()[0] == 1
            for path in MIGRATIONS:
                run_script(conn, path)
            assert conn.execute("select count(*) from h4.products").fetchone()[0] == 2
    finally:
        drop_database(admin, name)


def test_migrations_apply_on_plain_postgres_without_supabase_roles():
    """Regression for an unguarded REVOKE: anon/authenticated do not exist outside Supabase."""
    admin, name, url = create_database("h4_plain")
    try:
        # Roles are cluster-wide and earlier modules create them; remove so this models plain PostgreSQL.
        # Local disposable cluster only. Their databases are already dropped, so nothing depends on them.
        admin.execute("drop role if exists anon")
        admin.execute("drop role if exists authenticated")
        apply_migrations(url, bootstrap=False)
        with psycopg.connect(url) as conn:
            assert conn.execute("select count(*) from pg_roles where rolname in ('anon','authenticated')"
                                ).fetchone()[0] == 0
            assert conn.execute("select count(*) from h4.products").fetchone()[0] == 2
            assert conn.execute("select has_function_privilege('h4_bhive_runtime', "
                                "'h4.markets_covering_point(text, double precision, double precision)', 'execute')"
                                ).fetchone()[0]
    finally:
        drop_database(admin, name)
