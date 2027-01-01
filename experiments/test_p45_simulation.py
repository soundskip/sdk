import array
import json
from pathlib import Path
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
                p45.validate(result, self.case)
        self.case.complete = False
        with self.assertRaises(ValueError):
            p45.validate({"status": "resolved", "predicted": self.case.sponsor}, self.case)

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


if __name__ == "__main__":
    unittest.main()
