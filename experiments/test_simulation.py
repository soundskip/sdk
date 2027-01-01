import array
import contextlib
import copy
import io
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile
import unittest
from types import SimpleNamespace
from unittest import mock

import benchmark
import simulation


class GenerationTests(unittest.TestCase):
    def test_all_families_are_deterministic_and_partition_truth(self):
        for index, family in enumerate(simulation.FAMILIES):
            with self.subTest(family=family):
                a = simulation.make_case(index, long_ms=6000)
                b = simulation.make_case(index, long_ms=6000)
                self.assertEqual(a.reference, b.reference)
                self.assertEqual(a.local, b.local)
                self.assertEqual(a.truth, b.truth)
                spans = sorted(a.truth["sponsor"] + a.truth["editorial"])
                self.assertEqual(spans[0][0], 0)
                self.assertEqual(spans[-1][1], a.truth["durationMs"])
                for previous, following in zip(spans, spans[1:]):
                    self.assertEqual(previous[1], following[0])
                self.assertEqual(a.family, family)
                for span in spans:
                    self.assertLess(*span)

    def test_seeds_change_audio(self):
        self.assertNotEqual(simulation.make_case(0, 1).reference, simulation.make_case(0, 2).reference)

    def test_preroll_postroll_absent_and_multiple_breaks(self):
        cases = {family: simulation.make_case(i, long_ms=6000) for i, family in enumerate(simulation.FAMILIES)}
        self.assertEqual(cases["preroll"].marks[0][0], 0)
        self.assertEqual(cases["postroll"].marks[-1][1], simulation.milliseconds(cases["postroll"].reference))
        self.assertFalse(cases["absent"].truth["sponsor"])
        self.assertTrue(cases["absent"].truth["emptyBreaks"])
        self.assertGreater(len(cases["multi-break"].marks), 1)
        self.assertFalse(cases["incomplete"].complete)

    def test_long_episode_preserves_first_hour_then_bounds_repetitions(self):
        index = simulation.FAMILIES.index("long")
        with mock.patch.object(simulation, "noise", side_effect=lambda ms, rng: array.array("h", [1]) * (ms * 8)):
            long = simulation.make_case(index, long_ms=3600000)
            short = simulation.make_case(index + len(simulation.FAMILIES), long_ms=3600000)
        self.assertEqual(long.truth["durationMs"], 3600000)
        self.assertLessEqual(short.truth["durationMs"], 90000)


class KnownInsideGateTests(unittest.TestCase):
    def setUp(self):
        self.thresholds = {"maxWrongCandidates": 0, "maxEditorialLossMs": 0, "minEasyRecall": 0.95,
                           "maxResolveP95Ms": 2000, "maxLongResolveMs": 30000, "maxRssBytes": 1000}

    def rows(self, repeats=2):
        rows = []
        for family in simulation.FAMILIES:
            positive = family in simulation.KNOWN_INSIDE or family in simulation.EASY
            truth = {"durationMs": 100, "sponsor": [[20, 40]] if positive else [],
                     "editorial": [[0, 20], [40, 100]] if positive else [[0, 100]], "emptyBreaks": []}
            predicted = truth["sponsor"] if family in simulation.KNOWN_INSIDE else []
            status = "resolved" if predicted else "abstain"
            row = {"family": family, "status": status, "predicted": predicted, "resolveMs": 1,
                   "metrics": benchmark.metrics(predicted, truth, status)}
            rows.extend(copy.deepcopy(row) for _ in range(repeats))
        return rows

    def report(self, rows):
        return simulation.summarize(rows, 10, 100, self.thresholds)

    def test_separate_cohort_preserves_broad_recall_failure(self):
        report = self.report(self.rows(100))
        self.assertEqual(report["totals"]["easyFullyCorrect"], 400)
        self.assertEqual(report["totals"]["easyCases"], 600)
        self.assertFalse(report["checks"]["easyRecall"])
        self.assertFalse(report["passed"])
        known = report["knownInside"]
        self.assertTrue(known["passed"])
        self.assertEqual(known["cases"], 700)
        self.assertEqual(known["fullyCorrect"], 700)
        self.assertEqual(set(known["byFamily"]),
                         {"identical", "midroll", "gain", "normalization", "fades", "reencode", "long"})
        self.assertTrue(all(group["recall"] == 1 for group in known["byFamily"].values()))

    def test_per_family_gate_prevents_aggregate_masking(self):
        rows = self.rows(100)
        gain = [row for row in rows if row["family"] == "gain"]
        for row in gain[:6]:
            row.update(status="abstain", predicted=[])
            row["metrics"].update(sponsorHitMs=0, sponsorMissMs=20)
        known = self.report(rows)["knownInside"]
        self.assertGreater(known["recall"], 0.95)
        self.assertEqual(known["byFamily"]["gain"]["recall"], 0.94)
        self.assertFalse(known["checks"]["familyRecall:gain"])
        self.assertFalse(known["passed"])
        gain[5].update(status="resolved", predicted=[[20, 40]])
        gain[5]["metrics"].update(sponsorHitMs=20, sponsorMissMs=0)
        self.assertTrue(self.report(rows)["knownInside"]["passed"])

    def test_abstention_partial_and_empty_success_do_not_count_as_positive(self):
        for status, predicted, hit, miss in (("abstain", [], 0, 20),
                                             ("resolved", [[20, 30]], 10, 10),
                                             ("resolved", [], 0, 0)):
            rows = self.rows()
            for row in rows:
                if row["family"] in simulation.KNOWN_INSIDE:
                    row.update(status=status, predicted=predicted)
                    row["metrics"].update(sponsorHitMs=hit, sponsorMissMs=miss)
            with self.subTest(status=status, predicted=predicted):
                known = self.report(rows)["knownInside"]
                self.assertEqual(known["fullyCorrect"], 0)
                self.assertFalse(known["passed"])

    def test_missing_unmeasured_and_error_cases_fail(self):
        rows = self.rows()
        missing = [row for row in rows if row["family"] != "reencode"]
        known = self.report(missing)["knownInside"]
        self.assertFalse(known["checks"]["familyCoverage"])
        self.assertEqual(known["byFamily"]["reencode"]["recall"], 0)
        self.assertFalse(known["passed"])
        for status, check in (("not-run", "allCasesRun"), ("error", "noErrors")):
            altered = copy.deepcopy(rows)
            altered[0] = {"family": "identical", "status": status, "resolveMs": 0}
            with self.subTest(status=status):
                known = self.report(altered)["knownInside"]
                self.assertFalse(known["checks"][check])
                self.assertEqual(known["byFamily"]["identical"]["cases"], 2)
                self.assertEqual(known["byFamily"]["identical"]["fullyCorrect"], 1)
                self.assertFalse(known["passed"])

    def test_known_inside_threshold_cannot_follow_relaxed_broad_thresholds(self):
        rows = self.rows(100)
        for row in [row for row in rows if row["family"] == "gain"][:6]:
            row.update(status="abstain", predicted=[])
            row["metrics"].update(sponsorHitMs=0, sponsorMissMs=20)
        self.thresholds.update(minEasyRecall=0, maxWrongCandidates=100, maxEditorialLossMs=100)
        report = self.report(rows)
        self.assertTrue(report["checks"]["easyRecall"])
        self.assertEqual(report["knownInside"]["minRecall"], 0.95)
        self.assertFalse(report["knownInside"]["checks"]["familyRecall:gain"])
        hazard = next(row for row in rows if row["family"] == "editorial-substitution")
        hazard["metrics"].update(wrongSkips=1, editorialLossMs=1)
        report = self.report(rows)
        self.assertTrue(report["checks"]["wrongCandidates"])
        self.assertTrue(report["checks"]["editorialLoss"])
        self.assertFalse(report["knownInside"]["checks"]["wrongCandidates"])
        self.assertFalse(report["knownInside"]["checks"]["editorialLoss"])

    def test_all_family_safety_and_cost_gates_remain_active(self):
        for family, changes, check in (
                ("editorial-substitution", {"wrongSkips": 1}, "wrongCandidates"),
                ("editorial-between-anchors", {"editorialLossMs": 1}, "editorialLoss"),
                ("duplicate", {}, "negativeCandidates")):
            rows = self.rows()
            row = next(row for row in rows if row["family"] == family)
            row.update(status="resolved", predicted=[[20, 40]])
            row["metrics"].update(changes)
            with self.subTest(check=check):
                self.assertFalse(self.report(rows)["knownInside"]["checks"][check])
                self.assertFalse(self.report(rows)["knownInside"]["passed"])
        rows = self.rows()
        for row in rows:
            row["resolveMs"] = 40000
        report = simulation.summarize(rows, 10, 1001, self.thresholds)
        for check in ("resolveLatency", "longLatency", "memory"):
            self.assertFalse(report["knownInside"]["checks"][check])
        self.assertFalse(report["knownInside"]["passed"])

    def test_cli_keeps_broad_failed_visible_and_selects_only_exit_gate(self):
        report = self.report(self.rows())
        with tempfile.TemporaryDirectory() as root:
            output = Path(root) / "report.json"
            for flags, code in (([], 1), (["--check-known-inside"], 0)):
                argv = ["simulation.py", "--profile", "smoke", "--ffmpeg", "--worker",
                        "./target/release/examples/simulation_worker --engine acoustic", "--output", str(output), *flags]
                stdout = io.StringIO()
                with mock.patch.object(sys, "argv", argv), contextlib.redirect_stdout(stdout), \
                        mock.patch.object(simulation, "run", return_value=copy.deepcopy(report)) as run:
                    with self.assertRaises(SystemExit) as error:
                        simulation.main()
                self.assertEqual(error.exception.code, code)
                saved = json.loads(output.read_text())
                self.assertFalse(saved["passed"])
                self.assertFalse(saved["checks"]["easyRecall"])
                self.assertTrue(saved["knownInside"]["passed"])
                console = json.loads(stdout.getvalue())
                self.assertEqual(console["broadGateResult"], "FAILED")
                self.assertFalse(console["checks"]["easyRecall"])
                self.assertEqual(console["knownInside"]["gateResult"], "PASSED")
                self.assertEqual(console["exitGate"], "knownInside" if flags else "broad")
                self.assertEqual(run.call_args.args[0].cases, 44)

    def test_cli_restricts_known_inside_exit_to_worker_smoke_with_codec(self):
        for flags in ([], ["--ffmpeg"], ["--worker", "worker"],
                      ["--ffmpeg", "--worker", "worker", "--profile", "comprehensive"]):
            argv = ["simulation.py", "--check-known-inside", "--output", "/unused", *flags]
            with mock.patch.object(sys, "argv", argv), contextlib.redirect_stderr(io.StringIO()), \
                    mock.patch.object(simulation, "run") as run:
                with self.assertRaises(SystemExit) as error:
                    simulation.main()
                self.assertEqual(error.exception.code, 2)
                run.assert_not_called()


class SafetyTests(unittest.TestCase):
    def test_result_contract_rejects_invalid_candidates(self):
        case = simulation.make_case(0)
        for result in ({"status": "abstain", "predicted": [[1, 2]]},
                       {"status": "resolved", "predicted": [[2, 1]]},
                       {"status": "skipped", "predicted": []},
                       {"status": "resolved", "predicted": [[True, 2]]},
                       {"status": "resolved", "predicted": [[1, 2], [1, 3]]}):
            with self.subTest(result=result), self.assertRaises(ValueError):
                simulation.validate_result(result, case)
        case.complete = False
        with self.assertRaises(ValueError):
            simulation.validate_result({"status": "resolved", "predicted": [[1, 2]]}, case)

    def test_baseline_abstains_on_duplicate_silence_and_edges(self):
        backend = simulation.Envelope()
        for family in ("duplicate", "repeat-transition", "silence", "unrelated", "corrupt", "incomplete", "preroll", "postroll"):
            case = simulation.make_case(simulation.FAMILIES.index(family), long_ms=6000)
            result = backend.resolve(case.reference, case.local, case.marks, complete=case.complete)
            self.assertEqual(result["status"], "abstain", family)
            self.assertEqual(result["predicted"], [], family)

    def test_between_anchor_editorial_hazard_is_counted(self):
        case = simulation.make_case(simulation.FAMILIES.index("editorial-between-anchors"))
        result = simulation.Envelope().resolve(case.reference, case.local, case.marks, complete=True)
        self.assertEqual(result["status"], "resolved")
        metrics = benchmark.metrics(result["predicted"], case.truth, result["status"])
        self.assertEqual(metrics["editorialLossMs"], 200)
        self.assertEqual(metrics["wrongSkips"], 1)

    def test_abstaining_control_fails_recall_gate_and_omissions_fail_coverage(self):
        case = simulation.make_case(0)
        rows = [{"family": "identical", "status": "abstain", "predicted": [], "resolveMs": 1,
                 "metrics": benchmark.metrics([], case.truth, "abstain")},
                {"family": "reencode", "status": "not-run"}]
        thresholds = {"maxWrongCandidates": 0, "maxEditorialLossMs": 0, "minEasyRecall": 0.95,
                      "maxResolveP95Ms": 2000, "maxLongResolveMs": 30000, "maxRssBytes": 1000}
        report = simulation.summarize(rows, 10, 100, thresholds)
        self.assertFalse(report["passed"])
        self.assertFalse(report["checks"]["easyRecall"])
        self.assertFalse(report["checks"]["allCasesRun"])
        self.assertEqual(report["totals"]["sponsorMissMs"], case.truth["durationMs"] - sum(b-a for a, b in case.truth["editorial"]))

    def test_backend_errors_remain_errors_and_metadata_cannot_replace_case_identity(self):
        args = SimpleNamespace(cases=1, start_index=0, profile="smoke", seed=1, long_ms=6000, worker=None, plugin=None,
                               backend="envelope", ffmpeg=False, min_easy_recall=0.95,
                               max_resolve_ms=2000, max_long_resolve_ms=30000, max_rss_mib=512)
        with mock.patch.object(simulation.Envelope, "resolve", side_effect=RuntimeError("sentinel")):
            report = simulation.run(args)
        self.assertEqual(report["totals"]["errors"], 1)
        self.assertFalse(report["passed"])
        self.assertIn("sentinel", report["rows"][0]["reason"])
        result = simulation.validate_result({"status": "abstain", "predicted": [], "family": "identical"},
                                            simulation.make_case(0))
        self.assertNotIn("family", result)
        args.start_index = simulation.FAMILIES.index("reencode")
        args.ffmpeg = True
        with mock.patch.object(simulation, "reencode", side_effect=TimeoutError("codec sentinel")), \
                mock.patch.object(simulation.fixtures, "command", return_value=b"mock codec\n"):
            report = simulation.run(args)
        row = report["rows"][0]
        self.assertEqual(row["id"], "00012-reencode")
        self.assertEqual(row["status"], "error")
        self.assertEqual(row["resolveMs"], 0)
        self.assertGreater(row["generationMs"], 0)
        self.assertIn("codec sentinel", row["reason"])

    def test_harness_mutation_fails_both_gate_sets(self):
        args = SimpleNamespace(cases=1, start_index=0, profile="smoke", seed=1, long_ms=6000, worker=None, plugin=None,
                               backend="envelope", ffmpeg=False, min_easy_recall=0.95,
                               max_resolve_ms=2000, max_long_resolve_ms=30000, max_rss_mib=512)
        with mock.patch.object(simulation.fixtures, "digest", return_value="before") as digest:
            def resolve(*unused, **kwargs):
                digest.return_value = "after"
                return {"status": "abstain", "predicted": []}
            with mock.patch.object(simulation.Envelope, "resolve", side_effect=resolve):
                report = simulation.run(args)
        for gates in (report, report["knownInside"]):
            self.assertFalse(gates["checks"]["harnessUnchanged"])
            self.assertFalse(gates["passed"])

    def test_worker_eof_and_timeout_are_errors(self):
        with tempfile.TemporaryDirectory() as root:
            worker = simulation.Worker(shlex.join([sys.executable, "-c", "pass"]), root)
            try:
                case = simulation.make_case(0)
                with self.assertRaises((ValueError, BrokenPipeError)):
                    worker.resolve(case.reference, case.local, case.marks, complete=True)
            finally:
                worker.close()
            worker = simulation.Worker(shlex.join([sys.executable, "-c", "import sys; sys.stdin.read()"]), root)
            try:
                with mock.patch.object(worker.responses, "get", side_effect=simulation.queue.Empty):
                    with self.assertRaises(TimeoutError):
                        worker.resolve(case.reference, case.local, case.marks, complete=True)
            finally:
                worker.close()

    def test_cli_rejects_nonfinite_and_invalid_limits(self):
        for flags in (["--min-easy-recall", "nan"], ["--max-resolve-ms", "inf"],
                      ["--cases", "0"], ["--long-ms", "1"], ["--start-index", "-1"]):
            with mock.patch.object(sys, "argv", ["simulation.py", "--output", "/unused", *flags]), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as error:
                    simulation.main()
                self.assertEqual(error.exception.code, 2)

    def test_persistent_worker_receives_no_truth_or_case_tags(self):
        with tempfile.TemporaryDirectory() as root:
            script = Path(root) / "worker.py"
            script.write_text('''import json, os, sys
for line in sys.stdin:
    request = json.loads(line)
    assert set(request) == {"schemaVersion", "reference", "local", "marks", "clock", "complete"}
    assert os.path.isfile(request["reference"]) and os.path.isfile(request["local"])
    print(json.dumps({"status":"abstain", "predicted":[], "reason":str(os.getpid())}), flush=True)
''')
            worker = simulation.Worker(shlex.join([sys.executable, str(script)]), root)
            try:
                case = simulation.make_case(0)
                first = worker.resolve(case.reference, case.local, case.marks, complete=True)
                second = worker.resolve(case.reference, case.local, case.marks, complete=True)
                self.assertEqual(first["reason"], second["reason"])
            finally:
                worker.close()

    @unittest.skipUnless(os.environ.get("SOUNDSKIP_BENCH_FFMPEG"), "test-only FFmpeg opt-in")
    def test_independent_encodes_preserve_clock_and_change_both_inputs(self):
        with tempfile.TemporaryDirectory() as root:
            case = simulation.make_case(simulation.FAMILIES.index("reencode"))
            before = copy.deepcopy(case)
            simulation.reencode(case, root)
            self.assertEqual(len(before.reference), len(case.reference))
            self.assertEqual(len(before.local), len(case.local))
            self.assertNotEqual(before.reference, case.reference)
            self.assertNotEqual(before.local, case.local)
            self.assertNotEqual(case.reference, case.local)
            self.assertEqual(before.truth, case.truth)


if __name__ == "__main__":
    unittest.main()
