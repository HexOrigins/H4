"""Static guards for the migrations: ordering, rollback pairing, checksum drift and unsafe SQL."""
import hashlib
import pathlib
import re

import pytest

ROOT = pathlib.Path(__file__).resolve().parents[1]
MIGRATIONS = sorted((ROOT / "supabase" / "migrations").glob("*.sql"))
ROLLBACKS = {p.name.split("_")[0]: p for p in (ROOT / "supabase" / "rollbacks").glob("*.down.sql")}
DOCS = {p.name.split("_")[0]: p for p in (ROOT / "docs" / "migrations").glob("*.md")}


def sha(path: pathlib.Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def strip_sql(text: str) -> str:
    """Remove comments so scans inspect statements, not prose."""
    return re.sub(r"--[^\n]*", "", text)


def test_three_migrations_with_strictly_increasing_unique_versions():
    versions = [p.name.split("_")[0] for p in MIGRATIONS]
    assert versions == ["20261019095730", "20261019101446", "20270101000000"]
    assert versions == sorted(set(versions))
    for path in MIGRATIONS:
        assert re.fullmatch(r"\d{14}_[a-z0-9_]+\.sql", path.name), path.name


def test_every_migration_has_a_rollback_and_a_proposal_document():
    for path in MIGRATIONS:
        version = path.name.split("_")[0]
        assert version in ROLLBACKS and version in DOCS, version
    assert set(ROLLBACKS) == set(DOCS) == {p.name.split("_")[0] for p in MIGRATIONS}


def test_rollbacks_are_not_inside_the_migrations_directory():
    assert not list((ROOT / "supabase" / "migrations").glob("*down*"))


@pytest.mark.parametrize("path", MIGRATIONS, ids=lambda p: p.name)
def test_checksums_quoted_in_proposal_docs_match_the_files(path):
    version = path.name.split("_")[0]
    doc = DOCS[version].read_text()
    quoted = set(re.findall(r"\b[0-9a-f]{64}\b", doc))
    assert sha(path) in quoted, f"{path.name}: migration checksum missing or stale in {DOCS[version].name}"
    assert sha(ROLLBACKS[version]) in quoted, f"{version}: rollback checksum missing or stale"
    known = {sha(p) for p in [*MIGRATIONS, *ROLLBACKS.values()]}
    assert quoted <= known, f"{DOCS[version].name} quotes an obsolete checksum: {quoted - known}"


@pytest.mark.parametrize("path", MIGRATIONS, ids=lambda p: p.name)
def test_line_counts_quoted_in_proposal_docs_match_the_files(path):
    doc = DOCS[path.name.split("_")[0]].read_text()
    quoted = re.search(r"\((\d+) lines\)", doc)
    assert quoted, f"{path.name}: proposal doc does not state a line count"
    assert int(quoted.group(1)) == len(path.read_text().splitlines())


def test_second_migration_declares_its_dependency():
    assert "20261019095730_h4_geo_foundation" in MIGRATIONS[1].read_text()


def test_migrations_contain_no_destructive_or_login_sql():
    for path in MIGRATIONS:
        sql = strip_sql(path.read_text()).lower()
        for pattern in (r"\bdrop\s+(table|schema|role|database|extension|function|trigger|policy)\b", r"\btruncate\b",
                        r"\bdrop\s+owned\b", r"\balter\s+role\b.*\bsuperuser\b", r"\bcreate\s+role\b.*\blogin\b(?!\s*,)",
                        r"\bpassword\b", r"service_role", r"\bgrant\s+all\b", r"\bto\s+public\b", r"\bbypassrls\b",
                        r"\bexpose\b", r"alter\s+system"):
            assert not re.search(pattern, sql), (path.name, pattern)


def test_only_the_purge_function_deletes_and_only_it_is_security_definer():
    all_sql = "\n".join(strip_sql(p.read_text()).lower() for p in MIGRATIONS[:2])
    assert all_sql.count("security definer") == 1
    deletes = re.findall(r"\bdelete\s+from\b[^;]*", all_sql)
    assert len(deletes) == 1 and "geo_location_events" in deletes[0]
    purge = re.search(r"create or replace function h4\.purge_expired_location_events.*?\$\$;", all_sql, re.DOTALL)
    assert purge and "set search_path = ''" in purge.group(0)
    grants = re.findall(r"grant execute on function h4\.purge_expired_location_events\(interval\)\s+to\s+([^;]+);", all_sql)
    assert grants == ["h4_maintenance"], grants  # exactly one grantee: the maintenance role


def test_every_function_pins_an_empty_search_path():
    for path in MIGRATIONS:
        sql = strip_sql(path.read_text()).lower()
        for fn in re.findall(r"create (?:or replace )?function .*?\$\$;", sql, re.DOTALL):
            assert "set search_path = ''" in fn, (path.name, fn[:80])


def test_no_runtime_grants_of_update_delete_or_ddl_privileges():
    sql = "\n".join(strip_sql(p.read_text()).lower() for p in MIGRATIONS)
    for grant in re.findall(r"\bgrant\b[^;]*;", sql):
        # A product backend maintaining the membership rows in its own schema; RLS and no DELETE.
        own_schema = grant.startswith("grant select, insert, update on %i.%i to %i")
        if own_schema or "execute" in grant or "usage" in grant:
            continue
        assert not re.search(r"\b(update|delete|truncate|references|trigger|all)\b", grant), grant


def test_no_secret_like_strings_in_repository_sql_or_env_example():
    pattern = re.compile(r"(eyJ[A-Za-z0-9_-]{20,}|sbp_[A-Za-z0-9]{20,}|sk_(live|test)_|postgres(ql)?://[^\s:]+:[^\s@]{6,}@(?!127\.0\.0\.1))")
    for path in [*MIGRATIONS, *ROLLBACKS.values(), ROOT / ".env.example"]:
        assert not pattern.search(path.read_text()), path.name


def test_authorization_definer_functions_are_granted_only_to_h4_authz():
    sql = strip_sql(MIGRATIONS[2].read_text()).lower()
    definers = [fn for fn in re.findall(r"create or replace function h4\.\w+.*?\$\$;", sql, re.DOTALL) if "security definer" in fn]
    assert len(definers) == 5 and all("set search_path = ''" in fn for fn in definers)
    grants = re.findall(r"grant execute on function h4\.\w+\([^)]*\)\s+to\s+(\w+);", sql)
    assert grants == ["h4_authz"] * 4, grants
    assert "20261019095730_h4_geo_foundation" in MIGRATIONS[2].read_text()
