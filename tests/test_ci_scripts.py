"""The small scripts CI relies on: skipped tests must fail the run, and service waits must be stable, not one-shot."""
import importlib.util
import pathlib
import subprocess
import sys
import textwrap

import pytest

ROOT = pathlib.Path(__file__).resolve().parents[1]


def load(name):
    spec = importlib.util.spec_from_file_location(name, ROOT / "scripts" / f"{name}.py")
    module = importlib.util.module_from_spec(spec)  # type: ignore[arg-type]
    spec.loader.exec_module(module)  # type: ignore[union-attr]
    return module


def junit(tmp_path, tests=10, skipped=0, failures=0, errors=0, name="junit.xml"):
    path = tmp_path / name
    path.write_text(textwrap.dedent(f"""\
        <?xml version="1.0" encoding="utf-8"?>
        <testsuites><testsuite name="pytest" errors="{errors}" failures="{failures}" skipped="{skipped}" tests="{tests}" time="1.0"></testsuite></testsuites>"""))
    return str(path)


def test_clean_junit_passes(tmp_path):
    assert load("ci_assert_no_skips").main([junit(tmp_path)]) == 0


@pytest.mark.parametrize("kwargs", [{"skipped": 1}, {"failures": 1}, {"errors": 1}, {"tests": 0}])
def test_skips_failures_errors_and_empty_runs_fail(tmp_path, kwargs):
    assert load("ci_assert_no_skips").main([junit(tmp_path, **kwargs)]) == 1


def test_multiple_reports_are_summed_and_any_skip_fails(tmp_path):
    module = load("ci_assert_no_skips")
    assert module.summarize([junit(tmp_path, name="a.xml"), junit(tmp_path, tests=5, skipped=2, name="b.xml")]) == (15, 2, 0, 0)
    assert module.main([junit(tmp_path, name="a.xml"), junit(tmp_path, tests=5, skipped=2, name="b.xml")]) == 1


def test_no_arguments_is_a_usage_error():
    assert load("ci_assert_no_skips").main([]) == 2


def test_the_script_runs_as_a_process(tmp_path):
    ok = subprocess.run([sys.executable, str(ROOT / "scripts" / "ci_assert_no_skips.py"), junit(tmp_path)], capture_output=True, text=True, check=False)
    bad = subprocess.run([sys.executable, str(ROOT / "scripts" / "ci_assert_no_skips.py"), junit(tmp_path, skipped=3)], capture_output=True, text=True, check=False)
    assert ok.returncode == 0 and "skipped=0" in ok.stdout and bad.returncode == 1 and "skipped=3" in bad.stdout


def test_wait_requires_consecutive_successes_and_resets_on_failure():
    waiter = load("ci_wait_for_services")
    calls = {"n": 0}

    def flaky():  # up, down, then stable: the early success must not count
        calls["n"] += 1
        if calls["n"] == 2:
            raise ConnectionError("restarting")

    assert waiter.wait("svc", flaky, timeout=5, consecutive=3, interval=0) is True
    assert calls["n"] == 5  # success, failure (reset), then three in a row


def test_wait_times_out_with_failure():
    waiter = load("ci_wait_for_services")

    def down():
        raise ConnectionError("refused")

    assert waiter.wait("svc", down, timeout=0.2, consecutive=3, interval=0.01) is False


def test_wait_cli_requires_a_target_and_reports_unreachable_services():
    waiter = load("ci_wait_for_services")
    with pytest.raises(SystemExit):
        waiter.main([])
    assert waiter.main(["--redis", "redis://127.0.0.1:9/0", "--timeout", "1", "--interval", "0.2", "--consecutive", "2"]) == 1


def test_scripts_with_a_shebang_are_executable_in_git():
    """Ruff's EXE001 is skipped on WSL, so only a real Linux CI runner would notice: check the mode Git records."""
    listing = subprocess.run(["git", "ls-files", "-s", "scripts"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.splitlines()
    assert listing
    for line in listing:
        meta, path = line.split("\t")
        mode = meta.split()[0]
        has_shebang = (ROOT / path).read_text().startswith("#!")
        assert (mode == "100755") == has_shebang, f"{path}: git mode {mode}, shebang={has_shebang}"
