#!/usr/bin/env python3
"""Common CI gate for analyzer result envelopes (COMMON-F06/F07).

Consumes a gate configuration plus the envelope files it names and applies
every fail-closed rule from the shared analyzer-rs common result contract v1
(section 8). Standard library only: no third-party packages, no network.

Usage:
    python3 analyzer_gate.py --config gate.json [--quiet]

Gate config (all fields except ``id`` optional)::

    {
      "schema_version": 1,
      "expected_head": "40-hex or null",
      "analyzers": [
        {
          "id": "cargo-architecture",
          "result": "path/to/envelope.json",
          "required": true,
          "allow_skip": false,
          "trusted_contract_digest": "sha256:...",
          "max_important_unresolved": 0
        }
      ]
    }

The JSON report goes to stdout; a human summary goes to stderr. Exit codes:
0 = PASS, 1 = FAIL, 2 = configuration error.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from typing import Any

SCHEMA_VERSION = 1
STATES = {"executed", "skipped", "not-applicable", "error"}
RESULTS = {"pass", "fail", "not-evaluated"}
OUTCOMES = {"PASS", "FAIL", "ERROR", "SKIP"}
HEX40 = re.compile(r"^[0-9a-f]{40}$")
SHA256 = re.compile(r"^sha256:[0-9a-f]{64}$")

RESULT_MISSING = "result-missing"
RESULT_CORRUPT = "result-corrupt"
RESULT_UNKNOWN_SCHEMA = "result-unknown-schema"
RESULT_WRONG_TOOL = "result-wrong-tool"
RESULT_INVALID_STATUS = "result-invalid-status"
RESULT_SKIP = "result-skip"
RESULT_ERROR = "result-error"
RESULT_FAIL = "result-fail"
RESULT_HEAD_MISSING = "result-head-missing"
RESULT_HEAD_MISMATCH = "result-head-mismatch"
RESULT_CONTRACT_TAMPERED = "result-contract-tampered"
RESULT_COVERAGE = "result-coverage"
RESULT_EXIT_INCONSISTENT = "result-exit-inconsistent"
RESULT_STALE = "result-stale"
CONFIG_DUPLICATE = "config-duplicate"


class ConfigError(Exception):
    """Malformed gate configuration (exit 2, never a silent PASS)."""


def _dedupe(items: list[str]) -> list[str]:
    seen: set[str] = set()
    ordered: list[str] = []
    for item in items:
        if item not in seen:
            seen.add(item)
            ordered.append(item)
    return ordered


def load_config(path: str) -> dict[str, Any]:
    """Read and validate the gate configuration (fail-closed)."""
    try:
        with open(path, encoding="utf-8") as handle:
            data = json.load(handle)
    except OSError as exc:
        raise ConfigError(f"cannot read gate config {path}: {exc}") from exc
    except json.JSONDecodeError as exc:
        raise ConfigError(f"gate config {path} is not JSON: {exc}") from exc

    if not isinstance(data, dict):
        raise ConfigError("gate config must be a JSON object")
    config_version = data.get("schema_version")
    if isinstance(config_version, bool) or config_version != SCHEMA_VERSION:
        raise ConfigError(
            f"unsupported gate config schema_version: {config_version!r}"
        )

    expected_head = data.get("expected_head")
    if expected_head is not None and (
        not isinstance(expected_head, str) or not HEX40.match(expected_head)
    ):
        raise ConfigError("expected_head must be null or a 40-char lowercase hex SHA")

    raw_analyzers = data.get("analyzers")
    if not isinstance(raw_analyzers, list) or not raw_analyzers:
        raise ConfigError("analyzers must be a non-empty list")

    analyzers: list[dict[str, Any]] = []
    for index, entry in enumerate(raw_analyzers):
        if not isinstance(entry, dict):
            raise ConfigError(f"analyzers[{index}] must be an object")
        analyzer_id = entry.get("id")
        if not isinstance(analyzer_id, str) or not analyzer_id.strip():
            raise ConfigError(f"analyzers[{index}].id must be a non-empty string")
        result = entry.get("result")
        if result is not None and not isinstance(result, str):
            raise ConfigError(f"analyzers[{index}].result must be a path string")
        required = entry.get("required", True)
        if not isinstance(required, bool):
            raise ConfigError(f"analyzers[{index}].required must be a boolean")
        allow_skip = entry.get("allow_skip", False)
        if not isinstance(allow_skip, bool):
            raise ConfigError(f"analyzers[{index}].allow_skip must be a boolean")
        trusted = entry.get("trusted_contract_digest")
        if trusted is not None and (
            not isinstance(trusted, str) or not SHA256.match(trusted)
        ):
            raise ConfigError(
                f"analyzers[{index}].trusted_contract_digest must be "
                "'sha256:<64 lowercase hex>' or null"
            )
        maximum = entry.get("max_important_unresolved", 0)
        if isinstance(maximum, bool) or not isinstance(maximum, int) or maximum < 0:
            raise ConfigError(
                f"analyzers[{index}].max_important_unresolved must be an integer >= 0"
            )
        analyzers.append(
            {
                "id": analyzer_id,
                "result": result,
                "required": required,
                "allow_skip": allow_skip,
                "trusted_contract_digest": trusted,
                "max_important_unresolved": maximum,
            }
        )

    return {"expected_head": expected_head, "analyzers": analyzers}


def derive_outcome(state: str, result: str) -> str:
    """Outcome implied by state x result (common contract §3).

    `executed + not-evaluated` is absent from the §3 table; it maps to ERROR
    so it can never read as PASS (mirrors `Outcome::derive` in
    `architecture-analyzer`).
    """
    if state == "error":
        return "ERROR"
    if state in {"skipped", "not-applicable"}:
        return "SKIP"
    if result == "fail":
        return "FAIL"
    if result == "pass":
        return "PASS"
    # executed + not-evaluated (or an unknown pair): fail closed.
    return "ERROR"


def evaluate(analyzer: dict[str, Any], expected_head: str | None) -> tuple[Any, list[str]]:
    """Apply rules 1-8 and 10-11 to one analyzer envelope."""
    reasons: list[str] = []
    result_path = analyzer.get("result")
    if not result_path or not os.path.exists(result_path):
        return None, [RESULT_MISSING]
    try:
        with open(result_path, encoding="utf-8") as handle:
            envelope = json.load(handle)
    except (OSError, json.JSONDecodeError):
        return None, [RESULT_CORRUPT]
    if not isinstance(envelope, dict):
        return None, [RESULT_CORRUPT]

    # Rule 2: unknown schema version. `True == 1` in Python, so a boolean
    # version must be rejected explicitly.
    schema_version = envelope.get("schema_version")
    if isinstance(schema_version, bool) or schema_version != SCHEMA_VERSION:
        reasons.append(RESULT_UNKNOWN_SCHEMA)

    # Rule 3: wrong tool.
    tool = envelope.get("tool")
    if not isinstance(tool, dict) or tool.get("name") != analyzer["id"]:
        reasons.append(RESULT_WRONG_TOOL)

    # Rule 4: status/outcome vocabulary *and* outcome derivation. An
    # envelope may not claim PASS while its state/result say ERROR (or any
    # other contradictory combination). Values are guarded with isinstance:
    # a list/dict would otherwise raise TypeError on set membership.
    status = envelope.get("status")
    outcome = envelope.get("outcome")
    state = status.get("state") if isinstance(status, dict) else None
    check_result = status.get("result") if isinstance(status, dict) else None
    if (
        not isinstance(state, str)
        or state not in STATES
        or not isinstance(check_result, str)
        or check_result not in RESULTS
        or not isinstance(outcome, str)
        or outcome not in OUTCOMES
    ):
        reasons.append(RESULT_INVALID_STATUS)
    elif outcome != derive_outcome(state, check_result):
        reasons.append(RESULT_INVALID_STATUS)

    # Rule 5: ERROR/SKIP/FAIL fail a *required* analyzer. `allow_skip` can
    # additionally permit SKIP for a required one; `required: false` already
    # makes the analyzer optional, so its SKIP (and FAIL) is allowed.
    if analyzer["required"]:
        if outcome == "ERROR":
            reasons.append(RESULT_ERROR)
        elif outcome == "SKIP" and not analyzer["allow_skip"]:
            reasons.append(RESULT_SKIP)
        elif outcome == "FAIL":
            reasons.append(RESULT_FAIL)

    head = envelope.get("head")
    if not isinstance(head, dict):
        head = {}
    if expected_head is not None:
        resolved = head.get("resolved")
        # Rule 6: required HEAD evidence must be present and equal.
        if not isinstance(resolved, str) or not HEX40.match(resolved):
            reasons.append(RESULT_HEAD_MISSING)
        elif resolved != expected_head:
            reasons.append(RESULT_HEAD_MISMATCH)
        # Rule 11: a 40-hex requested head that disagrees with the run's
        # expected head is stale evidence, even when resolved looks fresh.
        requested = head.get("requested")
        if (
            isinstance(requested, str)
            and HEX40.match(requested)
            and requested != expected_head
        ):
            reasons.append(RESULT_STALE)

    # Rule 7: trusted contract digest.
    trusted = analyzer.get("trusted_contract_digest")
    if trusted is not None:
        contract = envelope.get("contract")
        digest = contract.get("digest") if isinstance(contract, dict) else None
        if digest != trusted:
            reasons.append(RESULT_CONTRACT_TAMPERED)

    # Rule 8: coverage allowance. A missing/non-integer count can never be
    # proven within the allowance, so it fails closed.
    coverage = envelope.get("coverage")
    important = (
        coverage.get("important_unresolved") if isinstance(coverage, dict) else None
    )
    if isinstance(important, bool) or not isinstance(important, int) or important < 0:
        reasons.append(RESULT_COVERAGE)
    elif important > analyzer["max_important_unresolved"]:
        reasons.append(RESULT_COVERAGE)

    # Rule 10: recorded exit code must agree with the outcome.
    exit_code = envelope.get("exit_code")
    if isinstance(exit_code, bool) or not isinstance(exit_code, int):
        reasons.append(RESULT_EXIT_INCONSISTENT)
    elif exit_code == 0 and outcome in {"FAIL", "ERROR"}:
        reasons.append(RESULT_EXIT_INCONSISTENT)
    elif exit_code != 0 and outcome == "PASS":
        reasons.append(RESULT_EXIT_INCONSISTENT)

    return outcome, _dedupe(reasons)


def run_gate(config: dict[str, Any]) -> dict[str, Any]:
    """Apply the gate rules to every configured analyzer."""
    entries: list[dict[str, Any]] = []
    all_reasons: list[str] = []
    seen: set[str] = set()
    for analyzer in config["analyzers"]:
        if analyzer["id"] in seen:
            # Rule 9: duplicate configuration.
            entries.append(
                {
                    "id": analyzer["id"],
                    "outcome": None,
                    "reasons": [CONFIG_DUPLICATE],
                }
            )
            all_reasons.append(CONFIG_DUPLICATE)
            continue
        seen.add(analyzer["id"])
        outcome, reasons = evaluate(analyzer, config["expected_head"])
        entries.append({"id": analyzer["id"], "outcome": outcome, "reasons": reasons})
        all_reasons.extend(reasons)
    all_reasons = sorted(set(all_reasons))
    exit_code = 0 if not all_reasons else 1
    return {
        "outcome": "PASS" if exit_code == 0 else "FAIL",
        "exit_code": exit_code,
        "analyzers": entries,
        "reasons": all_reasons,
    }


def print_human(report: dict[str, Any], stream: Any) -> None:
    stream.write(f"analyzer-gate: {report['outcome']} (exit {report['exit_code']})\n")
    for entry in report["analyzers"]:
        reasons = ", ".join(entry["reasons"]) or "ok"
        stream.write(f"  {entry['id']}: {entry['outcome'] or '-'} [{reasons}]\n")
    if report["reasons"]:
        stream.write("  reasons: " + ", ".join(report["reasons"]) + "\n")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Common fail-closed CI gate for analyzer result envelopes."
    )
    parser.add_argument("--config", required=True, help="gate configuration JSON")
    parser.add_argument(
        "--quiet", action="store_true", help="suppress the human summary on stderr"
    )
    args = parser.parse_args(argv)

    try:
        config = load_config(args.config)
    except ConfigError as exc:
        print(f"analyzer-gate: config error: {exc}", file=sys.stderr)
        print(
            json.dumps(
                {
                    "outcome": "ERROR",
                    "exit_code": 2,
                    "analyzers": [],
                    "reasons": ["config-invalid"],
                },
                indent=2,
            )
        )
        return 2

    report = run_gate(config)
    print(json.dumps(report, indent=2))
    if not args.quiet:
        print_human(report, sys.stderr)
    return report["exit_code"]


if __name__ == "__main__":
    sys.exit(main())
