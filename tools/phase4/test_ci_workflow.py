"""Exercise the required CI check against failed, skipped and cancelled jobs."""
from __future__ import annotations

import itertools
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import textwrap
import unittest


def require_pwsh(test: unittest.TestCase) -> None:
    """Skip locally without PowerShell; GitHub's runners all ship it, so CI must not skip."""
    if shutil.which("pwsh"):
        return
    if os.environ.get("GITHUB_ACTIONS") == "true":
        test.fail("pwsh is missing on this CI runner; the required-check gate test cannot run")
    test.skipTest("pwsh is not installed; the required-check gate test needs PowerShell 7")


class CiWorkflowTests(unittest.TestCase):
    def setUp(self) -> None:
        require_pwsh(self)

    def test_required_check_only_accepts_success_or_explicitly_unselected_jobs(self) -> None:
        workflow = (Path(__file__).resolve().parents[2] / ".github/workflows/ci.yml").read_text(
            encoding="utf-8"
        )
        gate = workflow.split("\n  rust-and-data:\n", 1)[1].split(
            "\n  windows-debug-and-data:\n", 1
        )[0]
        self.assertIn(
            "needs: [select-checks, windows-debug-and-data, windows-release, "
            "linux-core-and-data, linux-desktop, desktop-frontend, lean-proofs, kani-verify]",
            gate,
        )
        self.assertIn("if: ${{ always() }}", gate)
        self.assertIn("DEBUG_RESULT: ${{ needs.windows-debug-and-data.result }}", gate)
        self.assertIn("RELEASE_RESULT: ${{ needs.windows-release.result }}", gate)
        self.assertIn("LEAN_SELECTED: ${{ needs.select-checks.outputs.lean }}", gate)
        self.assertIn("LEAN_RESULT: ${{ needs.lean-proofs.result }}", gate)
        self.assertIn("KANI_RESULT: ${{ needs.kani-verify.result }}", gate)
        for job, output in (
            ("windows-debug-and-data", "rust"),
            ("windows-release", "rust"),
            ("linux-core-and-data", "rust"),
            ("linux-desktop", "rust"),
            ("kani-verify", "rust"),
            ("desktop-frontend", "frontend"),
            ("lean-proofs", "lean"),
        ):
            section = re.split(r"\n  [a-z]", workflow.split(f"\n  {job}:\n", 1)[1], maxsplit=1)[0]
            self.assertIn("needs: select-checks", section)
            self.assertIn("if: ${{ needs.select-checks.outputs." + output + " == 'true' }}", section)
        lean_section = re.split(
            r"\n  [a-z]", workflow.split("\n  lean-proofs:\n", 1)[1], maxsplit=1
        )[0]
        self.assertIn("timeout-minutes: 10", lean_section)
        self.assertIn("ELAN_SHA256:", lean_section)
        self.assertIn("lake build", lean_section)
        self.assertIn("AuditAxioms.lean", lean_section)
        self.assertIn('{"propext", "Classical.choice", "Quot.sound"}', lean_section)
        kani_section = re.split(
            r"\n  [a-z]", workflow.split("\n  kani-verify:\n", 1)[1], maxsplit=1
        )[0]
        self.assertIn("timeout-minutes: 15", kani_section)
        self.assertIn("kani-verifier --version 0.69.0", kani_section)
        self.assertIn("cargo-kani --lib --output-format=terse --jobs", kani_section)
        self.assertIn("git diff --exit-code -- Cargo.lock", kani_section)
        kani_header, kani_steps_raw = kani_section.split("\n    steps:\n", 1)
        self.assertNotRegex(kani_header, r"(?m)^\s*RUSTUP_TOOLCHAIN:")
        kani_steps = {
            step.splitlines()[0].strip(): step
            for step in kani_steps_raw.split("\n      - name: ")
            if step.strip()
        }
        self.assertIn('RUSTUP_TOOLCHAIN: "1.97.0"', kani_steps["Setup Rust"])
        self.assertIn('RUSTUP_TOOLCHAIN: "1.97.0"', kani_steps["Install Kani verifier"])
        self.assertNotIn("RUSTUP_TOOLCHAIN:", kani_steps["Run Kani proofs"])
        self.assertIn("~/.rustup/toolchains/beta-*", kani_steps["Cache Kani verifier"])
        self.assertIn("rust-toolchain-version", kani_steps["Ensure Kani toolchain"])
        self.assertIn("toolchain/bin/rustc", kani_steps["Ensure Kani toolchain"])
        script = textwrap.dedent(gate.split("        run: |\n", 1)[1])
        cases = []
        valid_combos = (
            ("true", "true", "true"),
            ("true", "true", "false"),
            ("false", "true", "true"),
            ("false", "true", "false"),
            ("false", "false", "true"),
            ("false", "false", "false"),
        )
        for rust, frontend, lean in valid_combos:
            expected = "success" if rust == "true" else "skipped"
            baseline = {
                "SCOPE_RESULT": "success",
                "RUST_SELECTED": rust,
                "FRONTEND_SELECTED": frontend,
                "LEAN_SELECTED": lean,
                "DEBUG_RESULT": expected,
                "RELEASE_RESULT": expected,
                "LINUX_RESULT": expected,
                "LINUX_DESKTOP_RESULT": expected,
                "KANI_RESULT": expected,
                "FRONTEND_RESULT": "success" if frontend == "true" else "skipped",
                "LEAN_RESULT": "success" if lean == "true" else "skipped",
            }
            cases.append({"env": baseline, "pass": True})
            for debug, release in itertools.product(
                ("success", "failure", "cancelled", "skipped"), repeat=2
            ):
                cases.append({"env": {**baseline, "DEBUG_RESULT": debug, "RELEASE_RESULT": release},
                              "pass": debug == release == expected})
            for key in (
                "SCOPE_RESULT",
                "LINUX_RESULT",
                "LINUX_DESKTOP_RESULT",
                "KANI_RESULT",
                "FRONTEND_RESULT",
                "LEAN_RESULT",
            ):
                for value in ("success", "failure", "cancelled", "skipped"):
                    cases.append({"env": {**baseline, key: value}, "pass": value == baseline[key]})
            for key in ("RUST_SELECTED", "FRONTEND_SELECTED", "LEAN_SELECTED"):
                for value in ("", "TRUE", "invalid"):
                    cases.append({"env": {**baseline, key: value}, "pass": False})
        # Rust without frontend is invalid regardless of whether Lean is selected.
        cases.append({
            "env": {
                **cases[0]["env"],
                "RUST_SELECTED": "true",
                "FRONTEND_SELECTED": "false",
                "FRONTEND_RESULT": "skipped",
                "LEAN_SELECTED": "true",
                "LEAN_RESULT": "success",
            },
            "pass": False,
        })
        cases.append({
            "env": {
                **cases[0]["env"],
                "RUST_SELECTED": "true",
                "FRONTEND_SELECTED": "false",
                "FRONTEND_RESULT": "skipped",
                "LEAN_SELECTED": "false",
                "LEAN_RESULT": "skipped",
            },
            "pass": False,
        })
        harness = '''
$gate = {
''' + script + '''
}
$cases = $env:GATE_CASES | ConvertFrom-Json
foreach ($case in $cases) {
    foreach ($entry in $case.env.PSObject.Properties) {
        [Environment]::SetEnvironmentVariable($entry.Name, [string]$entry.Value)
    }
    $passed = $true
    try { & $gate } catch { $passed = $false }
    if ($passed -ne $case.pass) { throw "Wrong gate outcome: $($case | ConvertTo-Json -Compress)" }
}
'''
        result = subprocess.run(
            ["pwsh", "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", harness],
            env={**os.environ, "GATE_CASES": json.dumps(cases)},
            capture_output=True, text=True, check=False, timeout=30,
        )
        self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
