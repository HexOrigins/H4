#!/usr/bin/env python3
"""Fail CI if a pytest junit report shows any skipped, errored or failed test, or no tests at all.

A skipped integration test is not a pass: it usually means a service was missing. Usage: ci_assert_no_skips.py junit.xml [more.xml]
"""
import sys
import xml.etree.ElementTree as ET


def summarize(paths: list[str]) -> tuple[int, int, int, int]:
    tests = skipped = failures = errors = 0
    for path in paths:
        root = ET.parse(path).getroot()
        suites = [root] if root.tag == "testsuite" else list(root.iter("testsuite"))
        for suite in suites:
            tests += int(suite.get("tests", 0))
            skipped += int(suite.get("skipped", 0))
            failures += int(suite.get("failures", 0))
            errors += int(suite.get("errors", 0))
    return tests, skipped, failures, errors


def main(argv: list[str]) -> int:
    if not argv:
        print("usage: ci_assert_no_skips.py junit.xml [...]", file=sys.stderr)
        return 2
    tests, skipped, failures, errors = summarize(argv)
    print(f"tests={tests} skipped={skipped} failures={failures} errors={errors}")
    if tests == 0:
        print("no tests were collected", file=sys.stderr)
        return 1
    if skipped or failures or errors:
        print("CI requires zero skipped, failed and errored tests", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
