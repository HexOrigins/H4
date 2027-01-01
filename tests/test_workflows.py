"""Policy tests for the GitHub Actions workflows: what CI is allowed to contain. Pull requests from forks are untrusted."""
import json
import pathlib
import re
import shutil
import subprocess

import pytest
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
WORKFLOWS = ROOT / ".github" / "workflows"
CI_PATH = WORKFLOWS / "ci.yml"
WORKFLOW_PATHS = sorted([*WORKFLOWS.glob("*.yml"), *WORKFLOWS.glob("*.yaml")])
COMPOSITE = ROOT / ".github" / "actions" / "setup-python-env" / "action.yml"
CI = yaml.safe_load(CI_PATH.read_text())
# Policy applies to what the workflow DOES, not to the comments that explain it: scan the parsed structure, not the raw file.
CI_TEXT = json.dumps(CI)
CI_RAW = CI_PATH.read_text()
PROJECT_REF = re.compile(r"\b[a-z]{20}\b")  # the shape of a hosted Supabase project ref


def triggers(doc):
    return doc.get(True, doc.get("on"))  # PyYAML reads the bare key `on` as boolean True


def all_steps(doc):
    for name, job in doc["jobs"].items():
        for step in job.get("steps", []):
            yield name, step


def run_blocks(doc):
    return [(name, step["run"]) for name, step in all_steps(doc) if "run" in step]


# -- every workflow ---------------------------------------------------------------------------------------------------------------
@pytest.mark.parametrize("path", [*WORKFLOW_PATHS, COMPOSITE], ids=lambda p: p.name)
def test_every_third_party_action_is_pinned_to_a_full_commit_sha_with_a_version_comment(path):
    uses = re.findall(r"^\s*-?\s*uses:\s*(\S+)(.*)$", path.read_text(), flags=re.MULTILINE)
    assert uses, path.name
    for ref, rest in uses:
        if ref.startswith("./"):
            continue  # local composite action, reviewed in this repository
        assert re.fullmatch(r"[\w.-]+/[\w./-]+@[0-9a-f]{40}", ref), f"{path.name}: {ref} is not pinned to a full SHA"
        assert re.search(r"#\s*v\d+\.\d+\.\d+", rest), f"{path.name}: {ref} lacks a `# vX.Y.Z` version comment"


@pytest.mark.parametrize("doc", [yaml.safe_load(p.read_text()) for p in WORKFLOW_PATHS], ids=[p.name for p in WORKFLOW_PATHS])
def test_workflows_default_to_read_only_permissions_and_have_timeouts(doc):
    assert doc["permissions"] == {"contents": "read"}
    for name, job in doc["jobs"].items():
        assert 0 < job["timeout-minutes"] <= 30, name
        granted = job.get("permissions", {})
        assert not any(v == "write" for v in granted.values()), f"{name} requests write permissions"


@pytest.mark.parametrize("doc", [yaml.safe_load(p.read_text()) for p in WORKFLOW_PATHS], ids=[p.name for p in WORKFLOW_PATHS])
def test_checkouts_never_persist_credentials_and_untrusted_triggers_are_absent(doc):
    on = json.dumps(triggers(doc))
    assert "pull_request_target" not in on and "workflow_run" not in on
    checkouts = [step for _, step in all_steps(doc) if step.get("uses", "").startswith("actions/checkout@")]
    assert checkouts
    for step in checkouts:
        assert step["with"]["persist-credentials"] is False


@pytest.mark.parametrize("doc", [yaml.safe_load(p.read_text()) for p in WORKFLOW_PATHS], ids=[p.name for p in WORKFLOW_PATHS])
def test_inputs_and_event_data_are_never_interpolated_into_shell_scripts(doc):
    for name, script in run_blocks(doc):
        for expression in re.findall(r"\$\{\{\s*([^}]+?)\s*\}\}", script):
            assert not re.match(r"(inputs|github\.event|github\.head_ref|github\.actor)", expression), f"{name}: {expression} in a run script"


def test_the_composite_action_installs_from_the_lockfile_only():
    text = COMPOSITE.read_text()
    assert "uv sync --locked --extra dev" in text and 'python-version: "3.12"' in text and "secrets." not in text


def test_lockfile_is_current():
    uv = shutil.which("uv")
    if uv is None:
        pytest.skip("uv is not installed")
    result = subprocess.run([uv, "lock", "--check"], cwd=ROOT, capture_output=True, text=True, check=False, timeout=120)
    assert result.returncode == 0, result.stderr


# -- CI ---------------------------------------------------------------------------------------------------------------------------
def test_ci_triggers_are_pull_requests_into_main_and_pushes_to_main():
    on = triggers(CI)
    assert on == {"pull_request": {"branches": ["main"]}, "push": {"branches": ["main"]}}


@pytest.mark.parametrize("path", [*WORKFLOW_PATHS, COMPOSITE], ids=lambda p: p.name)
def test_nothing_a_pull_request_runs_can_reach_a_secret_or_a_hosted_project(path):
    text = path.read_text()
    assert "secrets." not in text and "secrets: inherit" not in text and "pull_request_target" not in json.dumps(yaml.safe_load(text))
    assert "SUPABASE_" not in text and "supabase.co" not in text and not PROJECT_REF.search(text)


def test_ci_has_no_hosted_supabase_access():
    for name, script in run_blocks(CI):
        assert not re.search(r"\bsupabase\s+(link|db|migration|login|projects)\b", script), f"{name} calls the Supabase CLI"
    for job in CI["jobs"].values():
        assert "environment" not in job
    assert "127.0.0.1" in CI_TEXT  # every database URL in CI is a local throwaway container


def test_ci_has_the_required_separately_named_jobs():
    names = {job["name"] for job in CI["jobs"].values()}
    required = {"Ruff", "Pyright", "Full pytest suite (PostgreSQL 17 + Redis)", "Redis integration", "Dependency security audit",
                "Secret scan (gitleaks, full history)", "CI gate"}
    assert required <= names
    for fragment in ("PostGIS integration", "Migrations apply/rollback/reapply", "Product isolation and RLS", "Workflow lint", "Unit tests"):
        assert any(fragment in n for n in names), fragment


def test_the_rust_job_runs_every_test_including_the_end_to_end_one_and_gates_the_merge():
    job = CI["jobs"]["rust"]
    scripts = " ".join(s.get("run", "") for s in job["steps"])
    for command in ("cargo fmt --all -- --check", "-D warnings", "--include-ignored", "node scripts/test-ingestion.mjs"):
        assert command in scripts, command
    # The Rust coverage tests need PostGIS, so it must be up before they run.
    assert scripts.index("up -d --wait postgres") < scripts.index("--include-ignored")
    assert "rust" in CI["jobs"]["gate"]["needs"]


def test_database_jobs_run_on_postgres_17_postgis_3_5_and_15_postgis_3_3():
    for key in ("postgis-integration", "migrations", "isolation-rls"):
        job = CI["jobs"][key]
        images = [m["image"] for m in job["strategy"]["matrix"]["include"]]
        assert any(i.startswith("postgis/postgis:17-3.5@sha256:") for i in images) and any(i.startswith("postgis/postgis:15-3.3@sha256:") for i in images)
        assert job["strategy"]["fail-fast"] is False
        assert job["services"]["postgres"]["image"] == "${{ matrix.image }}"
        assert job["env"]["H4_REQUIRE_SERVICES"] == "1"


def test_service_images_are_digest_pinned_and_the_17_image_matches_the_dev_compose_file():
    compose = (ROOT / "docker" / "compose.dev.yml").read_text()
    for image in re.findall(r"postgis/postgis:17-3\.5@sha256:[0-9a-f]{64}", CI_RAW):
        assert image in compose, "CI and docker/compose.dev.yml must use the same PostGIS 17 digest"
    assert re.findall(r"image:\s*(\S+)", compose) and all("@sha256:" in i for i in re.findall(r"image:\s*(\S+)", compose))
    for image in re.findall(r"image:\s*(postgis/\S+)", CI_RAW):
        assert "@sha256:" in image


def test_every_integration_job_fails_on_skips_and_missing_services():
    for key in ("full-suite", "postgis-integration", "migrations", "isolation-rls", "redis-integration"):
        job = CI["jobs"][key]
        scripts = " ".join(s.get("run", "") for s in job["steps"])
        assert job["env"]["H4_REQUIRE_SERVICES"] == "1", key
        assert "ci_assert_no_skips.py" in scripts and "ci_wait_for_services.py" in scripts and "--junitxml" in scripts, key


def test_the_full_suite_job_really_runs_everything_with_both_services():
    scripts = " ".join(s.get("run", "") for s in CI["jobs"]["full-suite"]["steps"])
    assert "docker compose -f docker/compose.dev.yml up -d --wait" in scripts
    assert re.search(r"pytest -q -p no:cacheprovider -rs --junitxml=junit-full\.xml\s*$", scripts.split("\n")[-1] or scripts, flags=re.MULTILINE) or "junit-full.xml" in scripts
    assert "--ignore" not in scripts and "-k " not in scripts and "--deselect" not in scripts


def test_the_gate_job_aggregates_every_other_job_and_fails_on_skips():
    gate = CI["jobs"]["gate"]
    assert gate["if"] == "always()"
    assert set(gate["needs"]) == set(CI["jobs"]) - {"gate"}
    script = " ".join(s.get("run", "") for s in gate["steps"])
    assert '!= "success"' in script and "sys.exit(1)" in script


def test_security_jobs_pin_their_tool_versions_and_verify_checksums():
    assert re.search(r"pip-audit==\d+\.\d+\.\d+", CI_RAW) and "--disable-pip" in CI_RAW and "uv export --locked" in CI_RAW
    scan = CI["jobs"]["secret-scan"]
    assert any(s.get("with", {}).get("fetch-depth") == 0 for s in scan["steps"])  # scan the full history
    text = json.dumps(scan)
    assert re.search(r"GITLEAKS_SHA256\W+[0-9a-f]{64}", text) and "sha256sum -c" in text and "--exit-code 1" in text and "--redact" in text
    assert re.search(r"actionlint-py==\d+\.\d+\.\d+\.\d+", CI_RAW)
    assert re.search(r"shellcheck-py==\d+\.\d+\.\d+\.\d+", CI_RAW)  # pinned, so local and CI lint the shell identically
