#!/bin/sh
# Pre-commit hook for architecture contract enforcement.
# Install: cp examples/ci-precommit/pre-commit.sh .git/hooks/pre-commit
#
# Blocks the commit when `cargo architecture check` reports violations
# (exit 1) or config/analysis errors (exit 2). Fail-closed: any tooling
# failure also blocks the commit.
set -eu

if ! command -v cargo >/dev/null 2>&1; then
    echo "pre-commit: cargo not found; blocking commit (fail-closed)" >&2
    exit 2
fi

if ! cargo architecture check; then
    echo "pre-commit: architecture violations found; commit blocked" >&2
    exit 1
fi

# SARIF smoke check: the document must stay parseable and versioned.
tmp="$(mktemp)"
trap 'rm -f "$tmp"' EXIT INT TERM
if ! cargo architecture check --format sarif >"$tmp"; then
    echo "pre-commit: sarif check failed; commit blocked" >&2
    exit 1
fi
if ! python3 -c "import json,sys; d=json.load(open(sys.argv[1])); assert d['version']=='2.1.0', d.get('version'); assert d['runs'][0]['tool']['driver']['rules'], 'no ruleDescriptors'" "$tmp"; then
    echo "pre-commit: sarif document invalid; commit blocked" >&2
    exit 1
fi

exit 0
