import array
from copy import deepcopy
import json
import os
from pathlib import Path
import shlex
import sys
import tempfile
import unittest
from unittest.mock import patch

import p45_simulation as p45


class ConstructionTests(unittest.TestCase):
    def case(self, family, **kwargs):
        return p45.make_case(p45.FAMILIES.index(family), **kwargs)

    def test_seed_replay_and_truth_partition(self):
        for family in p45.FAMILIES:
            first, second = self.case(family, long_seconds=15), self.case(family, long_seconds=15)
            self.assertEqual(first.local, second.local)
            self.assertEqual(first.sponsor, second.sponsor)
            spans = sorted(first.sponsor + p45.simulation.complement(first.sponsor, len(first.local)))
            cursor = 0
            for a, b in spans:
                self.assertEqual(a, cursor, family)
                self.assertLess(a, b)
                cursor = b
            self.assertEqual(cursor, len(first.local), family)

    def test_known_alternate_is_preexisting_unseen_is_not(self):
        for family in ("known-alternate", "unseen-fill"):
            case = self.case(family)
            a, b = case.sponsor[0]
            local_fill = case.local[a:b]
            known = [r.samples[r.start:r.end] for refs in case.references for r in refs]
            self.assertEqual(local_fill in known, family == "known-alternate")
        a = self.case("known-original", seed=123)
        b = self.case("known-original", seed=456)
        self.assertNotEqual(p45.pcm_hash(a.local), p45.pcm_hash(b.local))

    def test_independent_alternatives_never_come_from_listener(self):
        for family in ("known-alternate", "unseen-fill", "editorial-island"):
            case = self.case(family)
            before = [[p45.pcm_hash(r.samples) for r in refs] for refs in case.references]
            case.local[:] = array.array("h", [0]) * len(case.local)
            self.assertEqual(before, [[p45.pcm_hash(r.samples) for r in refs] for refs in case.references])

    def test_listener_duplicate_truth_has_two_intervals(self):
        for family in ("duplicate-listener", "alternate-ambiguity"):
            case = self.case(family)
            self.assertEqual(len(case.sponsor), 2)
            self.assertLessEqual(case.sponsor[-1][-1], len(case.local))

    def test_request_contains_only_matcher_inputs(self):
        case = self.case("editorial-island")
        with tempfile.TemporaryDirectory() as root:
            request = p45.request_for(case, Path(root))
        self.assertEqual(set(request), {"schemaVersion", "clock", "breaks", "local", "complete", "context", "maxWork"})
        serialized = json.dumps(request)
        for forbidden in ("truth", "sponsorSamples", "seed", "family", "expected", case.family):
            self.assertNotIn(forbidden, serialized)
        self.assertEqual(request["breaks"][0]["labels"], case.labels[0])

    def test_transform_inverse_is_independent_sample_clock(self):
        original = array.array("h", range(1000))
        transformed, inverse = p45.transform(original, .973, .025)
        for source in (100, 400, 800):
            self.assertLessEqual(abs(transformed[inverse(source)] - source), 1)


class MetricTests(unittest.TestCase):
    def setUp(self):
        self.case = p45.make_case(0)

    def test_always_abstain_cannot_pass_full_gate(self):
        row = {"family": self.case.family, "status": "abstain", "resolveMs": 1,
               **p45.score(self.case, {"predicted": []}, "variants")}
        summary = p45.summarize([row], "variants", 1, 1)
        self.assertFalse(summary["passed"])
        self.assertFalse(summary["checks"]["supportedKnownPositive"])
        self.assertGreater(summary["totalSponsorMissMs"], 0)

    def test_partial_multibreak_hit_cannot_pass_control(self):
        case = p45.make_case(p45.FAMILIES.index("multi-break"))
        result = {"predicted": case.sponsor[:1]}
        for engine in ("variants", "alignment"):
            metric = p45.score(case, result, engine)
            self.assertTrue(metric["safePositive"])
            self.assertFalse(metric["supportedPositive"])
        trimmed = [[a + 1000, b - 1000] for a, b in case.sponsor]
        self.assertTrue(p45.score(case, {"predicted": trimmed}, "alignment")["supportedPositive"])
        self.assertFalse(p45.score(case, {"predicted": trimmed}, "variants")["supportedPositive"])

    def test_editorial_island_reports_loss_and_missed_sponsor(self):
        case = p45.make_case(p45.FAMILIES.index("editorial-island"))
        start, end = case.sponsor[0][0], case.sponsor[-1][1]
        metric = p45.score(case, {"predicted": [[start, end]]}, "alignment")
        self.assertEqual(metric["editorialLossSamples"], 3200)
        self.assertEqual(metric["wrongCandidates"], 1)
        self.assertFalse(metric["safePositive"])
        miss = p45.score(case, {"predicted": []}, "alignment")
        self.assertEqual(miss["sponsorHitSamples"], 0)
        self.assertGreater(miss["sponsorMissSamples"], 0)

    def test_label_policy_is_separate_from_acoustic_evidence(self):
        case = p45.make_case(p45.FAMILIES.index("disagreement"))
        result = {"predicted": case.sponsor}
        self.assertTrue(p45.score(case, result, "variants")["unexpectedCandidate"])
        self.assertFalse(p45.score(case, result, "alignment")["unexpectedCandidate"])

    def test_invalid_candidates_are_errors_not_abstentions(self):
        for result in ({"status": "abstain", "predicted": self.case.sponsor},
                       {"status": "resolved", "predicted": [[0, len(self.case.local) + 1]]},
                       {"status": "resolved", "predicted": [[0.5, 2]]},
                       {"status": "resolved", "predicted": [[1, 2], [1, 3]]},
                       {"status": "error", "predicted": [], "workerCpuMs": float("nan")}):
            with self.assertRaises(ValueError):
                p45.validate(result, self.case, "variants")
        self.case.complete = False
        with self.assertRaises(ValueError):
            p45.validate({"status": "resolved", "predicted": self.case.sponsor}, self.case, "variants")

    def test_review_only_raw_loss_is_not_hidden(self):
        result = {"predicted": [], "evidence": [{"level": "ReviewOnly", "references": [{"interval": [0, 160]}]}]}
        metric = p45.score(self.case, result, "variants")
        self.assertEqual(metric["editorialLossSamples"], 0)
        self.assertEqual(metric["rawReferenceEditorialLossSamples"], 160)
        self.assertEqual(metric["reviewOnlyDecisions"], 1)

    def test_missing_requested_case_cannot_pass(self):
        summary = p45.summarize([], "alignment", 27, None)
        self.assertFalse(summary["checks"]["allRequestedMeasured"])
        self.assertFalse(summary["phoneBudgetProxy"]["passed"])

    def test_codec_length_change_does_not_relabel_truth(self):
        with tempfile.TemporaryDirectory() as root, patch.object(p45.fixtures, "command", return_value=b"\0\0"):
            with self.assertRaises(ValueError):
                p45.codec_roundtrip(self.case.local, Path(root), "test", "64k")

    def test_expected_ineligible_errors_stay_errors_and_are_separate(self):
        case = p45.make_case(p45.FAMILIES.index("intro"))
        reason = p45.expected_ineligibility(case, "variants")
        self.assertEqual(reason, "missing-required-reference-context")
        self.assertIsNone(p45.expected_ineligibility(case, "alignment"))
        row = {"family": "intro", "status": "error", "predicted": [],
               "expectedIneligibleReason": reason,
               "reason": "invalid local acoustic data: invalid mark or insufficient preceding context"}
        summary = p45.summarize([row], "variants", 1, 1)
        self.assertEqual(summary["errorCount"], 1)
        self.assertEqual(summary["expectedIneligibleErrors"], 1)
        self.assertEqual(summary["measured"], 0)
        self.assertFalse(summary["passed"])
        self.assertTrue(summary["ciChecks"]["allRequestedAccounted"])
        row["reason"] = "unrelated decoder failure"
        self.assertFalse(p45.expected_rejection(row))
        self.assertEqual(p45.summarize([row], "variants", 1, 1)["unexpectedErrors"], 1)
        row.update(status="resolved", reason="", predicted=case.sponsor, resolveMs=1)
        self.assertFalse(p45.summarize([row], "variants", 1, 1)["ciChecks"]["allRequestedAccounted"])

    def test_ci_safety_includes_small_editorial_edits(self):
        case = p45.make_case(p45.FAMILIES.index("small-editorial-island"))
        prediction = [[case.sponsor[0][0], case.sponsor[-1][1]]]
        row = {"family": case.family, "status": "resolved", "resolveMs": 1,
               **p45.score(case, {"predicted": prediction}, "variants")}
        summary = p45.summarize([row], "variants", 1, 1)
        self.assertFalse(summary["ciChecks"]["zeroEditorialLoss"])
        self.assertFalse(summary["ciPassed"])

    def test_prior_failed_target_is_immutable_visible_data(self):
        self.assertEqual(p45.PRIOR["broadGateResult"], "FAILED")
        self.assertEqual((p45.PRIOR["broadEasyResolved"], p45.PRIOR["broadEasyRequested"]), (400, 600))
        self.assertFalse(p45.PRIOR["rerunByThisSuite"])


def ideal_alignment_rows():
    rows = []
    for index, family in enumerate(p45.FAMILIES):
        case = p45.make_case(index, long_seconds=15)
        predicted = case.sponsor if family in p45.CONTROL else []
        result = {"status": "resolved" if predicted else "abstain", "predicted": predicted,
                  "work": case.max_work if family == "work-limit" else 0}
        rows.append({"family": family, "resolveMs": 1, "maxWork": case.max_work,
                     "inputComplete": case.complete, **result,
                     **p45.score(case, result, "alignment")})
    return rows


class WorkBudgetTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rows = ideal_alignment_rows()

    def test_alignment_candidate_is_forbidden_only_for_exhaustion_control(self):
        case = p45.make_case(p45.FAMILIES.index("work-limit"))
        for work in (10, 100000):
            with self.subTest(work=work):
                result = {"status": "resolved", "predicted": case.sponsor, "work": work}
                p45.validate(result, case, "alignment")
                self.assertFalse(p45.score(case, result, "variants")["unexpectedCandidate"])
                rows = deepcopy(self.rows)
                rows[case.index].update(result, **p45.score(case, result, "alignment"))
                summary = p45.summarize(rows, "alignment", len(rows), 1)
                self.assertFalse(summary["checks"]["zeroWrongCandidates"])
                self.assertEqual(summary["checks"]["alignmentWorkWithinBudget"], work <= case.max_work)
                self.assertFalse(summary["passed"])
                self.assertFalse(summary["ciPassed"])

    def test_budget_is_inclusive_and_excess_fails_even_when_abstaining(self):
        baseline = p45.summarize(self.rows, "alignment", len(self.rows), 1)
        self.assertTrue(baseline["passed"])
        self.assertTrue(baseline["ciPassed"])
        for family in ("work-limit", "known-original"):
            for excess in (1, 100000):
                with self.subTest(family=family, excess=excess):
                    rows = deepcopy(self.rows)
                    row = rows[p45.FAMILIES.index(family)]
                    row["work"] = row["maxWork"] + excess
                    summary = p45.summarize(rows, "alignment", len(rows), 1)
                    self.assertFalse(summary["checks"]["alignmentWorkWithinBudget"])
                    self.assertTrue(summary["checks"]["zeroWrongCandidates"])
                    self.assertFalse(summary["passed"])
                    self.assertFalse(summary["ciPassed"])
                    variants = p45.summarize(rows, "variants", len(rows), 1)
                    self.assertTrue(variants["passed"])
                    self.assertTrue(variants["ciPassed"])

    def test_alignment_work_requires_a_nonnegative_integer_measurement(self):
        case = p45.make_case(0)
        for status in ("resolved", "abstain"):
            for work in (None, -1, 1.5, True, "10"):
                with self.subTest(status=status, work=work), self.assertRaises(ValueError):
                    p45.validate({"status": status, "predicted": [], "work": work}, case, "alignment")
            with self.assertRaises(ValueError):
                p45.validate({"status": status, "predicted": []}, case, "alignment")
        p45.validate({"status": "abstain", "predicted": []}, case, "variants")
        p45.validate({"status": "error", "predicted": []}, case, "alignment")
        case.complete = False
        p45.validate({"status": "abstain", "predicted": []}, case, "alignment")
        self.assertTrue(p45.alignment_work_within_budget(
            {"status": "abstain", "inputComplete": False, "maxWork": 10}))
        for work in (None, -1, 1.5, True, "10"):
            self.assertFalse(p45.alignment_work_within_budget(
                {"status": "abstain", "work": work, "maxWork": 10}))
        self.assertFalse(p45.alignment_work_within_budget({"status": "abstain", "maxWork": 10}))
        self.assertFalse(p45.alignment_work_within_budget({"status": "abstain", "work": 1}))

    def test_simulated_overbudget_worker_fails_without_relabeling_or_trusting_its_budget(self):
        index = p45.FAMILIES.index("work-limit")
        case = p45.make_case(index)
        for candidate in (False, True):
            result = {"engine": "alignment", "status": "resolved" if candidate else "abstain",
                      "predicted": case.sponsor if candidate else [], "work": 100000,
                      "maxWork": 1000000, "inputComplete": False}
            with self.subTest(candidate=candidate), tempfile.TemporaryDirectory() as temporary:
                args = p45.argparse.Namespace(worker="simulated-negative-worker", start_index=index, cases=1,
                                             seed=20260405, long_seconds=15, scratch=Path(temporary),
                                             engine="alignment", ffmpeg=False)
                with patch.object(p45, "Worker") as worker:
                    worker.return_value.resolve_case.return_value = result
                    report = p45.run(args)
                row = report["rows"][0]
                self.assertEqual(row["status"], result["status"])
                self.assertEqual(row["work"], 100000)
                self.assertEqual(row["maxWork"], 10)
                self.assertTrue(row["inputComplete"])
                self.assertFalse(report["summary"]["checks"]["alignmentWorkWithinBudget"])
                self.assertEqual(row["unexpectedCandidate"], candidate)
                self.assertFalse(report["summary"]["passed"])
                self.assertFalse(report["summary"]["ciPassed"])

    @unittest.skipUnless(os.environ.get("SOUNDSKIP_P45_WORKER"), "set SOUNDSKIP_P45_WORKER to a trusted built worker")
    def test_real_alignment_worker_honors_exhaustion_and_still_resolves_control(self):
        with tempfile.TemporaryDirectory() as temporary:
            worker = p45.Worker(shlex.join([os.environ["SOUNDSKIP_P45_WORKER"], "--engine", "alignment"]), Path(temporary))
            try:
                for family in ("work-limit", "known-original"):
                    case = p45.make_case(p45.FAMILIES.index(family))
                    result = p45.validate(worker.resolve_case(case), case, "alignment")
                    self.assertEqual(result["engine"], "alignment")
                    self.assertTrue(p45.alignment_work_within_budget(
                        {**result, "maxWork": case.max_work, "inputComplete": case.complete}))
                    self.assertGreater(result["work"], 0)
                    metric = p45.score(case, result, "alignment")
                    if family == "work-limit":
                        self.assertEqual(result["status"], "abstain")
                        self.assertEqual(result["predicted"], [])
                        self.assertEqual(result["work"], 10)
                        self.assertTrue(any("WorkLimit" in r["withheld"] for evidence in result["evidence"]
                                            for r in evidence["references"]))
                        self.assertFalse(metric["unexpectedCandidate"])
                    else:
                        self.assertEqual(result["status"], "resolved")
                        self.assertTrue(metric["supportedPositive"])
            finally:
                worker.close()


class CodecTests(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("SOUNDSKIP_P45_FFMPEG"), "set SOUNDSKIP_P45_FFMPEG=1 to check MP3 round trips")
    def test_every_comprehensive_codec_fixture_preserves_clock_and_truth(self):
        first = p45.FAMILIES.index("reencode")
        with tempfile.TemporaryDirectory() as temporary:
            for index in range(first, 20 * len(p45.FAMILIES), len(p45.FAMILIES)):
                with self.subTest(index=index):
                    case = p45.make_case(index)
                    sponsor = deepcopy(case.sponsor)
                    lengths = [[(len(r.samples), r.start, r.end) for r in refs] for refs in case.references]
                    local = len(case.local)
                    p45.reencode(case, Path(temporary))
                    self.assertEqual(case.sponsor, sponsor)
                    self.assertEqual(len(case.local), local)
                    self.assertEqual([[(len(r.samples), r.start, r.end) for r in refs] for refs in case.references], lengths)


class CommandTests(unittest.TestCase):
    def test_every_profile_default_and_explicit_override(self):
        for profile, cases, seconds in (("smoke", 27, 60), ("comprehensive", 540, 3600)):
            for override in (False, True):
                with self.subTest(profile=profile, override=override), tempfile.TemporaryDirectory() as temporary:
                    root = Path(temporary)
                    argv = ["p45_simulation.py", "--engine", "alignment", "--profile", profile,
                            "--scratch", str(root), "--output", str(root / "report.json")]
                    if override:
                        argv += ["--cases", "3", "--long-seconds", "15", "--start-index", "25"]
                    report = {"summary": {"checks": dict.fromkeys(("zeroEditorialLoss", "zeroWrongCandidates",
                              "allRequestedMeasured", "alignmentWorkWithinBudget", "unchangedSourcesAndWorker"), True),
                              "passed": False}}
                    with patch.object(sys, "argv", argv), patch.object(p45, "run", return_value=report) as run, patch("builtins.print"):
                        self.assertEqual(p45.main(), 1)
                    args = run.call_args.args[0]
                    self.assertEqual(args.cases, 3 if override else cases)
                    self.assertEqual(args.long_seconds, 15 if override else seconds)
                    self.assertEqual(args.start_index, 25 if override else 0)

    def test_every_nonreport_exit_policy_enforces_alignment_work_budget(self):
        rows = ideal_alignment_rows()
        summary = p45.summarize(rows, "alignment", len(rows), 1)
        summary["checks"].update(alignmentWorkWithinBudget=False, unchangedSourcesAndWorker=True)
        summary["ciChecks"].update(alignmentWorkWithinBudget=False, unchangedSourcesAndWorker=True)
        summary.update(passed=False, ciPassed=False, phoneBudgetProxy={"passed": True})
        for gate in ("report", "safety", "smoke", "ci", "full", "phone"):
            with self.subTest(gate=gate), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                argv = ["p45_simulation.py", "--engine", "alignment", "--gate", gate,
                        "--scratch", str(root), "--output", str(root / "report.json")]
                with patch.object(sys, "argv", argv), patch.object(p45, "run", return_value={"summary": summary}), patch("builtins.print"):
                    self.assertEqual(p45.main(), 0 if gate == "report" else 1)
                report = json.loads((root / "report.json").read_text())
                self.assertEqual(report["exitGatePassed"], gate == "report")
                self.assertEqual(report["fullGateResult"], "FAILED")


if __name__ == "__main__":
    unittest.main()
