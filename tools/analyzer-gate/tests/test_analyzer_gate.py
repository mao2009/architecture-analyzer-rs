#!/usr/bin/env python3
"""Unit tests for the common analyzer gate (COMMON-F06/F07).

Each case produces an envelope with a fake analyzer shell script (a tiny
`cat`/`exit` program), then runs the gate as a subprocess and asserts the
fail-closed reason ids. Standard library only.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

GATE = Path(__file__).resolve().parents[1] / "analyzer_gate.py"

HEAD_A = "a" * 40
HEAD_B = "b" * 40
DIGEST = "sha256:" + "c" * 64
OTHER_DIGEST = "sha256:" + "d" * 64
TOOL_ID = "cargo-architecture"


def envelope(**overrides: object) -> dict:
    """A minimally valid envelope; nested dict overrides merge one level."""
    base = {
        "schema_version": 1,
        "tool": {"name": TOOL_ID, "version": "0.1.0"},
        "command": "check",
        "outcome": "PASS",
        "status": {"state": "executed", "result": "pass", "reason": None},
        "exit_code": 0,
        "head": {"requested": "HEAD", "resolved": HEAD_A, "base": None},
        "contract": {
            "path": "architecture.contract.json",
            "digest": DIGEST,
            "source": "explicit",
        },
        "coverage": {
            "complete": True,
            "analyzed_targets": 1,
            "skipped_targets": 0,
            "not_applicable_targets": 0,
            "unresolved": 0,
            "unsupported": 0,
            "important_unresolved": 0,
            "by_reason": {},
        },
        "summary": {"diagnostics": 0, "errors": 0, "warnings": 0, "notes": 0},
        "diagnostics": [],
        "duration_ms": 1,
    }
    for key, value in overrides.items():
        if isinstance(value, dict) and isinstance(base.get(key), dict):
            base[key] = {**base[key], **value}
        else:
            base[key] = value
    return base


class GateTest(unittest.TestCase):
    def setUp(self) -> None:
        self._temp = tempfile.TemporaryDirectory()
        self.dir = Path(self._temp.name)

    def tearDown(self) -> None:
        self._temp.cleanup()

    def path(self, name: str) -> Path:
        return self.dir / name

    def write_json(self, name: str, value: object) -> Path:
        path = self.path(name)
        path.write_text(json.dumps(value), encoding="utf-8")
        return path

    def fake_analyzer(self, name: str, payload: object, exit_code: int = 0) -> Path:
        """Run a fake analyzer shell script and capture its envelope output."""
        payload_path = self.write_json(f"{name}.payload.json", payload)
        script = self.path(f"{name}.sh")
        script.write_text('#!/bin/sh\ncat "$1"\nexit "$2"\n', encoding="utf-8")
        script.chmod(0o755)
        completed = subprocess.run(
            [str(script), str(payload_path), str(exit_code)],
            capture_output=True,
            check=False,
        )
        self.assertEqual(completed.returncode, exit_code)
        result = self.path(f"{name}.result.json")
        result.write_bytes(completed.stdout)
        return result

    def analyzer(self, result: Path | None = None, **overrides: object) -> dict:
        entry = {
            "id": TOOL_ID,
            "required": True,
            "allow_skip": False,
            "trusted_contract_digest": DIGEST,
            "max_important_unresolved": 0,
        }
        if result is not None:
            entry["result"] = str(result)
        entry.update(overrides)
        return entry

    def run_gate(self, analyzers: list[dict], expected_head: str | None = HEAD_A):
        config = self.write_json(
            "gate.json",
            {
                "schema_version": 1,
                "expected_head": expected_head,
                "analyzers": analyzers,
            },
        )
        completed = subprocess.run(
            [sys.executable, str(GATE), "--config", str(config)],
            capture_output=True,
            text=True,
            check=False,
        )
        try:
            report = json.loads(completed.stdout)
        except json.JSONDecodeError:
            report = None
        return completed.returncode, report, completed.stderr

    def reasons(self, report: dict) -> list[str]:
        return report["reasons"]

    # --- the case matrix -------------------------------------------------

    def test_all_pass(self) -> None:
        result = self.fake_analyzer("ok", envelope())
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 0, report)
        self.assertEqual(report["outcome"], "PASS")
        self.assertEqual(report["analyzers"][0]["reasons"], [])
        self.assertEqual(report["reasons"], [])

    def test_missing_file(self) -> None:
        code, report, _ = self.run_gate([self.analyzer(self.path("absent.json"))])
        self.assertEqual(code, 1)
        self.assertIn("result-missing", self.reasons(report))

    def test_corrupt_json(self) -> None:
        result = self.path("corrupt.json")
        result.write_text("{not json", encoding="utf-8")
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-corrupt", self.reasons(report))

    def test_unknown_schema(self) -> None:
        result = self.fake_analyzer("schema", envelope(schema_version=99))
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-unknown-schema", self.reasons(report))

    def test_wrong_tool(self) -> None:
        result = self.fake_analyzer(
            "tool", envelope(tool={"name": "some-other-analyzer", "version": "1"})
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-wrong-tool", self.reasons(report))

    def test_invalid_status(self) -> None:
        result = self.fake_analyzer(
            "status",
            envelope(status={"state": "bogus", "result": "pass", "reason": None}),
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-invalid-status", self.reasons(report))

    def test_outcome_derivation_mismatch_is_rejected(self) -> None:
        # state/result say ERROR but outcome claims PASS and exit 0: every
        # individual value is in-vocabulary, so only the derivation check
        # can catch it.
        inconsistent = envelope(
            outcome="PASS",
            status={"state": "error", "result": "not-evaluated", "reason": "boom"},
            exit_code=0,
        )
        result = self.fake_analyzer("derive", inconsistent)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-invalid-status", self.reasons(report))

    def test_skipped_state_result_pair_follows_section_three(self) -> None:
        # §3 defines skipped -> SKIP for *any* result, so this pair is legal
        # (the gate invents no stricter pairing). An outcome that contradicts
        # the derivation is still rejected by the test above.
        skipped = envelope(
            outcome="SKIP",
            status={"state": "skipped", "result": "pass", "reason": "not run"},
        )
        result = self.fake_analyzer("skip-pair", skipped)
        code, report, _ = self.run_gate([self.analyzer(result, allow_skip=True)])
        self.assertEqual(code, 0, report)
        self.assertEqual(report["reasons"], [])

    def test_non_string_status_values_are_rejected_not_crashing(self) -> None:
        # A list is unhashable: set membership would raise TypeError and
        # kill the JSON report if the gate did not guard the type first.
        weird = envelope(
            status={"state": ["executed"], "result": "pass", "reason": None}
        )
        result = self.fake_analyzer("weird-status", weird)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIsNotNone(report, "gate must still print a JSON report")
        self.assertIn("result-invalid-status", self.reasons(report))

    def test_boolean_schema_version_is_rejected(self) -> None:
        # In Python `True == 1`; a boolean version is not schema version 1.
        result = self.fake_analyzer("bool-schema", envelope(schema_version=True))
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-unknown-schema", self.reasons(report))

    def test_optional_analyzer_skip_is_allowed(self) -> None:
        # `required: false` makes the analyzer optional: SKIP passes even
        # without allow_skip (allow_skip only extends a *required* one).
        skipped = envelope(
            outcome="SKIP",
            status={"state": "skipped", "result": "not-evaluated", "reason": "x"},
        )
        result = self.fake_analyzer("optional-skip", skipped)
        code, report, _ = self.run_gate(
            [self.analyzer(result, required=False, allow_skip=False)]
        )
        self.assertEqual(code, 0, report)
        self.assertNotIn("result-skip", self.reasons(report))

    def test_required_skip_fails_unless_allowed(self) -> None:
        skipped = envelope(
            outcome="SKIP",
            status={"state": "skipped", "result": "not-evaluated", "reason": "x"},
        )
        result = self.fake_analyzer("skip", skipped)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-skip", self.reasons(report))

        code, report, _ = self.run_gate([self.analyzer(result, allow_skip=True)])
        self.assertEqual(code, 0, report)
        self.assertNotIn("result-skip", self.reasons(report))

    def test_required_error(self) -> None:
        failed = envelope(
            outcome="ERROR",
            status={"state": "error", "result": "not-evaluated", "reason": "boom"},
            exit_code=2,
        )
        result = self.fake_analyzer("error", failed, exit_code=2)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-error", self.reasons(report))

    def test_required_fail_is_rejected(self) -> None:
        # A required analyzer that actually evaluated and failed must not
        # read as a gate PASS just because its exit code is consistent.
        failed = envelope(
            outcome="FAIL",
            status={"state": "executed", "result": "fail", "reason": "v"},
            exit_code=1,
        )
        result = self.fake_analyzer("fail", failed, exit_code=1)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-fail", self.reasons(report))

    def test_one_fail_among_several_analyzers_fails_the_gate(self) -> None:
        ok = self.fake_analyzer("ok-multi", envelope())
        failed = self.fake_analyzer(
            "fail-multi",
            envelope(
                tool={"name": "other-analyzer", "version": "0.1.0"},
                outcome="FAIL",
                status={"state": "executed", "result": "fail", "reason": "v"},
                exit_code=1,
            ),
            exit_code=1,
        )
        code, report, _ = self.run_gate(
            [self.analyzer(ok), self.analyzer(failed, id="other-analyzer")]
        )
        self.assertEqual(code, 1)
        self.assertIn("result-fail", self.reasons(report))
        self.assertEqual(report["analyzers"][0]["reasons"], [])
        self.assertIn("result-fail", report["analyzers"][1]["reasons"])

    def test_optional_analyzer_fail_is_allowed(self) -> None:
        # Optional-analyzer policy is unchanged: only a *required* FAIL is a
        # gate failure.
        failed = envelope(
            outcome="FAIL",
            status={"state": "executed", "result": "fail", "reason": "v"},
            exit_code=1,
        )
        result = self.fake_analyzer("optional-fail", failed, exit_code=1)
        code, report, _ = self.run_gate([self.analyzer(result, required=False)])
        self.assertEqual(code, 0, report)
        self.assertNotIn("result-fail", self.reasons(report))

    def test_head_missing(self) -> None:
        result = self.fake_analyzer(
            "head-missing", envelope(head={"requested": None, "resolved": None})
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-head-missing", self.reasons(report))

    def test_head_mismatch(self) -> None:
        result = self.fake_analyzer(
            "head-mismatch", envelope(head={"resolved": HEAD_B})
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-head-mismatch", self.reasons(report))

    def test_contract_digest_mismatch(self) -> None:
        result = self.fake_analyzer("digest", envelope())
        code, report, _ = self.run_gate(
            [self.analyzer(result, trusted_contract_digest=OTHER_DIGEST)]
        )
        self.assertEqual(code, 1)
        self.assertIn("result-contract-tampered", self.reasons(report))

    def test_coverage_exceeded(self) -> None:
        result = self.fake_analyzer(
            "coverage", envelope(coverage={"important_unresolved": 3})
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-coverage", self.reasons(report))

        code, report, _ = self.run_gate(
            [self.analyzer(result, max_important_unresolved=3)]
        )
        self.assertEqual(code, 0, report)

    def test_duplicate_config(self) -> None:
        result = self.fake_analyzer("dup", envelope())
        code, report, _ = self.run_gate(
            [self.analyzer(result), self.analyzer(result)]
        )
        self.assertEqual(code, 1)
        self.assertIn("config-duplicate", self.reasons(report))
        self.assertEqual(
            report["analyzers"][1]["reasons"], ["config-duplicate"]
        )

    def test_exit_inconsistency(self) -> None:
        inconsistent = envelope(
            outcome="FAIL",
            status={"state": "executed", "result": "fail", "reason": "v"},
            exit_code=0,
        )
        result = self.fake_analyzer("exit", inconsistent)
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-exit-inconsistent", self.reasons(report))

    def test_stale_result(self) -> None:
        # resolved matches the expected head, but requested is another SHA:
        # the evidence mixes a stale request with a fresh resolution.
        result = self.fake_analyzer(
            "stale", envelope(head={"requested": HEAD_B, "resolved": HEAD_A})
        )
        code, report, _ = self.run_gate([self.analyzer(result)])
        self.assertEqual(code, 1)
        self.assertIn("result-stale", self.reasons(report))
        self.assertNotIn("result-head-mismatch", self.reasons(report))

    def test_config_error_exits_two(self) -> None:
        config = self.write_json(
            "bad-gate.json", {"schema_version": 2, "analyzers": []}
        )
        completed = subprocess.run(
            [sys.executable, str(GATE), "--config", str(config)],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(completed.returncode, 2)
        report = json.loads(completed.stdout)
        self.assertEqual(report["outcome"], "ERROR")
        self.assertEqual(report["exit_code"], 2)


if __name__ == "__main__":
    unittest.main()
