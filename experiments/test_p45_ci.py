import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import p45_ci


class DriverTests(unittest.TestCase):
    def test_plan_repeats_editorial_islands_across_twenty_seeds(self):
        plan = list(p45_ci.plan(("variants", "alignment"), 20))
        self.assertEqual(len(plan), 42)
        for engine in ("variants", "alignment"):
            indices = [index for which, _, index, _ in plan if which == engine and index is not None]
            self.assertEqual(indices, [16 + 27 * k for k in range(20)])
            self.assertIn(43, indices)
            self.assertIn(97, indices)

    def test_failure_does_not_stop_remaining_runs_or_hide_reports(self):
        calls = []

        def invoke(command, **kwargs):
            calls.append(command)
            path = Path(command[command.index("--output") + 1])
            report = {"exitGatePassed": len(calls) != 1, "exitGate": "ci", "fullGateResult": "FAILED",
                      "summary": {"editorialLossSamples": 160}, "sourceSha256": {"source": "fixed"},
                      "workerSha256": "fixed", "rows": []}
            path.write_text(json.dumps(report))
            return subprocess.CompletedProcess(command, 1 if len(calls) == 1 else 0, "", "")

        with tempfile.TemporaryDirectory() as root, patch.object(p45_ci.subprocess, "run", side_effect=invoke):
            summary = p45_ci.run(Path("worker"), Path(root) / "reports", Path(root) / "scratch",
                                 ("variants", "alignment"), 2, 20260405)
            self.assertEqual(len(calls), 6)
            self.assertFalse(summary["passed"])
            self.assertEqual(len(summary["runs"]), 6)
            self.assertTrue(summary["sameSourcesAndWorkerAcrossRuns"])
            self.assertTrue((Path(root) / "reports" / "summary.json").is_file())
            for item in summary["runs"]:
                self.assertTrue((Path(root) / "reports" / item["report"]).is_file())
                self.assertEqual(item["fullGateResult"], "FAILED")


if __name__ == "__main__":
    unittest.main()
