import copy
import json
import os
from pathlib import Path
import tempfile
import unittest

import acoustic
import benchmark
import fixtures
import media_clock


class MetricsTests(unittest.TestCase):
    def test_editorial_loss_and_one_to_one_boundary_errors(self):
        truth = {"durationMs": 10000, "sponsor": [[2000, 3000], [4000, 5000]],
                 "editorial": [[0, 2000], [3000, 4000], [5000, 10000]], "emptyBreaks": [6000]}
        result = benchmark.metrics([[1900, 5100], [5900, 6100]], truth, "resolved")
        self.assertEqual(result["wrongSkips"], 2)
        self.assertEqual(result["editorialLossMs"], 1400)
        self.assertEqual(result["sponsorMissMs"], 0)
        self.assertEqual(result["unmatchedTruthIntervals"], 1)
        self.assertEqual(result["unmatchedPredictedIntervals"], 1)
        self.assertEqual(result["emptyBreakWrongSkips"], 1)
        self.assertEqual(result["boundaryErrors"][0]["startErrorMs"], -100)
        self.assertEqual(result["boundaryErrors"][0]["endErrorMs"], 2100)

    def test_boundary_assignment_maximizes_matches_then_overlap(self):
        self.assertEqual(benchmark.boundary_pairs([[10, 15], [20, 60]], [[10, 30], [40, 60]], 100), [(0, 0), (1, 1)])
        self.assertEqual(benchmark.boundary_pairs([[190, 1500]], [[100, 200], [300, 1500]], 2000), [(1, 0)])

    def test_abstention_preserves_missed_sponsor_cost(self):
        result = benchmark.metrics([], {"durationMs": 10000, "sponsor": [[2000, 3000]],
                                       "editorial": [[0, 2000], [3000, 10000]], "emptyBreaks": []}, "abstain")
        self.assertEqual(result["sponsorMissMs"], 1000)
        self.assertTrue(result["abstained"])
        self.assertEqual(result["boundaryErrors"], [])

    def test_invalid_predictions_rejected(self):
        with self.assertRaises(ValueError):
            benchmark.metrics([[20, 30], [10, 40]], {"durationMs": 100}, "resolved")


class SuiteTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="soundskip-tests-")
        cls.root = Path(cls.temp.name)
        cls.path = fixtures.generate(cls.root, include_mp3=False)
        cls.suite = benchmark.load_suite(cls.path)

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def invalid_suite(self, mutate):
        suite = copy.deepcopy(self.suite)
        mutate(suite)
        path = self.root / "invalid.json"
        path.write_text(json.dumps(suite))
        with self.assertRaises((ValueError, KeyError, TypeError)):
            benchmark.load_suite(path)

    def test_duplicate_and_nonfinite_json_rejected(self):
        path = self.root / "invalid-shape.json"
        for text in ('{"schemaVersion": 1, "schemaVersion": 1}', '{"schemaVersion": NaN}'):
            path.write_text(text)
            with self.assertRaises(ValueError):
                benchmark.load_suite(path)
        self.invalid_suite(lambda s: s.update(schemaVersion=True))

    def test_truth_authentication_and_partition(self):
        self.invalid_suite(lambda s: s["authorization"].update(attested=False))
        self.invalid_suite(lambda s: s["cases"][0]["provenance"].update(kind="unverified"))
        self.invalid_suite(lambda s: s["cases"][0]["truth"].update(editorial=[[0, 5999], [9000, 15000]]))
        self.invalid_suite(lambda s: s["cases"][0]["truth"].update(sponsor=[[True, 9000]]))
        self.invalid_suite(lambda s: s["cases"][0]["local"].update(path="https://example.invalid/media.wav"))
        self.invalid_suite(lambda s: s["cases"][0]["local"].update(path="../outside.wav"))
        self.invalid_suite(lambda s: s["cases"][0]["local"].update(sha256="0" * 64))
        self.invalid_suite(lambda s: s["cases"][0].update(marks=[{"startFrame": 1, "endFrame": 2}]))
        self.invalid_suite(lambda s: s["cases"][0]["truth"].update(durationMs=20000, sponsor=[[15000, 20000]], editorial=[[0, 15000]]))
        self.invalid_suite(lambda s: s["cases"][0].update(marks=[{"startMs": 6000, "endMs": 16000}]))

    def test_human_manual_local_suite_accepted(self):
        suite = copy.deepcopy(self.suite)
        suite["authorization"]["kind"] = "authorized-local"
        for case in suite["cases"]:
            case["provenance"]["kind"] = "human-manual"
            case["provenance"]["method"] = "Unit-test placeholder attestation, not real listening labels"
        path = self.root / "human.json"
        path.write_text(json.dumps(suite))
        self.assertEqual(benchmark.load_suite(path)["authorization"]["kind"], "authorized-local")

    def test_acoustic_positive_negative_empty_and_editorial_hazard(self):
        result = benchmark.evaluate(self.path, "acoustic")
        rows = {r["id"]: r for r in result["rows"]}
        for name, expected in [("identical", [[6000, 9000]]), ("prefix-shift", [[6600, 9600]]),
                               ("short-ad", [[6000, 7800]])]:
            self.assertEqual(rows[name]["predicted"], expected)
        for name in ("anchor-edit", "duplicate", "reversed", "unrelated", "silence", "empty-break"):
            self.assertEqual(rows[name]["status"], "abstain", name)
            self.assertEqual(rows[name]["predicted"], [])
        self.assertEqual(rows["editorial-in-gap"]["metrics"]["editorialLossMs"], 1000)
        self.assertGreater(rows["identical"]["workerPeakRssBytes"], 0)
        self.assertGreater(rows["identical"]["localFingerprintMs"], 0)

    def test_mp3_duration_clock_and_metadata(self):
        path = self.root / "clock.mp3"
        frame = b"\xff\xfb\x90\x00" + bytes(413)
        path.write_bytes(b"ID3\x04\x00\x00\x00\x00\x00\x00" + frame * 40 + b"TAG" + bytes(125))
        clock = media_clock.inspect(path, "mp3")
        self.assertEqual(clock, {"durationMs": 1044, "frameCount": 40, "sampleRate": 44100})
        for data in (frame[:-1], frame + b"\xff\xfb\x94\x00" + bytes(380), b"ID3\x04\x00\x00\xff\xff\xff\xff"):
            path.write_bytes(data)
            with self.assertRaises(ValueError):
                media_clock.inspect(path, "mp3")

    def test_controlled_speech_cannot_masquerade_as_human_labels(self):
        suite = copy.deepcopy(self.suite)
        suite["authorization"]["kind"] = "authorized-derived-speech"
        for case in suite["cases"]:
            case["provenance"]["kind"] = "controlled-splice"
        path = self.root / "derived.json"
        path.write_text(json.dumps(suite))
        benchmark.load_suite(path)
        suite["cases"][0]["provenance"]["kind"] = "human-manual"
        path.write_text(json.dumps(suite))
        with self.assertRaises(ValueError):
            benchmark.load_suite(path)

    def test_weak_and_ambiguous_anchors(self):
        self.assertIsNone(acoustic.locate([0] * 50, [0] * 100)[0])
        features = acoustic.fingerprint(self.root / "reference.wav")
        anchor = features[200:250]
        self.assertIsNone(acoustic.locate(anchor, features + features)[0])
        with self.assertRaises(ValueError):
            acoustic.mark(features, [6001, 9000])


@unittest.skipUnless(os.environ.get("SOUNDSKIP_BENCH_CLI") and os.environ.get("SOUNDSKIP_BENCH_FFMPEG"),
                     "set SOUNDSKIP_BENCH_CLI and SOUNDSKIP_BENCH_FFMPEG=1 for real CLI/codec tests")
class CodecIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="soundskip-codec-tests-")
        cls.path = fixtures.generate(Path(cls.temp.name))
        cls.native = benchmark.evaluate(cls.path, "native", os.environ["SOUNDSKIP_BENCH_CLI"])
        cls.acoustic = benchmark.evaluate(cls.path, "acoustic")

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def test_real_native_cli_and_raw_frame_clock(self):
        rows = {r["id"]: r for r in self.native["rows"]}
        self.assertEqual(self.native["totals"]["errors"], 0)
        for name in ("identical", "prefix-shift", "short-ad", "mp3-identical", "mp3-prefix-shift", "mp3-short-ad"):
            self.assertEqual(rows[name]["status"], "resolved", name)
            self.assertEqual(rows[name]["metrics"]["boundaryErrors"][0]["startErrorMs"], 0)
            self.assertEqual(rows[name]["metrics"]["boundaryErrors"][0]["endErrorMs"], 0)
        for name in ("reencoded", "reencoded-shift", "reencoded-duplicate", "reencoded-unrelated", "anchor-edit", "duplicate", "reversed", "unrelated", "silence",
                     "mp3-duplicate", "mp3-reversed", "mp3-anchor-edit"):
            self.assertEqual(rows[name]["status"], "abstain", name)
        for name in ("empty-break", "mp3-empty"):
            self.assertEqual(rows[name]["predicted"], [])
            self.assertEqual(rows[name]["metrics"]["editorialLossMs"], 0)
        self.assertEqual(rows["editorial-in-gap"]["metrics"]["editorialLossMs"], 1000)
        self.assertGreater(rows["mp3-editorial-in-gap"]["metrics"]["editorialLossMs"], 1000)

    def test_native_strict_input_rejections(self):
        root, cli = self.path.parent, os.environ["SOUNDSKIP_BENCH_CLI"]
        source = root / "reference-frames.mp3"
        base = [cli, "mark", str(source), "--episode", fixtures.EPISODE, "--version", "1"]
        marked, _ = benchmark.run_cli(base + ["--start-frame", "230", "--end-frame", "345"])
        self.assertEqual(marked.returncode, 0)
        document = json.loads(marked.stdout)
        for changes in ({"unknownField": True}, {"episodeKey": "b" * 64},
                        {"segments": document["segments"] * 2}):
            changed = dict(document, **changes)
            annotations = root / "invalid-annotations.json"
            annotations.write_text(json.dumps(changed))
            result, _ = benchmark.run_cli([cli, "resolve", str(source), "--episode", fixtures.EPISODE,
                                           "--annotations", str(annotations)])
            self.assertNotEqual(result.returncode, 0)
        for flags in (["--start-ms", "6001", "--end-ms", "9001"],
                      ["--start-frame", "230", "--end-ms", "9000"]):
            result, _ = benchmark.run_cli(base + flags)
            self.assertNotEqual(result.returncode, 0)
        truncated = root / "truncated.mp3"
        truncated.write_bytes(source.read_bytes()[:-1])
        for path in (truncated, root / "reencoded.mp3", root / "mp3-duplicate.mp3"):
            result, _ = benchmark.run_cli([cli, "mark", str(path), "--episode", fixtures.EPISODE,
                                           "--version", "1", "--start-frame", "230", "--end-frame", "345"])
            self.assertNotEqual(result.returncode, 0, path.name)

    def test_genuinely_reencoded_nonmusic_acoustic(self):
        rows = {r["id"]: r for r in self.acoustic["rows"]}
        for name in ("reencoded", "reencoded-shift"):
            self.assertEqual(rows[name]["status"], "resolved", name)
            errors = rows[name]["metrics"]["boundaryErrors"][0]
            self.assertLessEqual(abs(errors["startErrorMs"]), 20)
            self.assertLessEqual(abs(errors["endErrorMs"]), 20)
            self.assertNotEqual(rows[name]["referenceSha256"], rows[name]["localSha256"])
        for name in ("reencoded-duplicate", "reencoded-unrelated"):
            self.assertEqual(rows[name]["status"], "abstain", name)
            self.assertEqual(rows[name]["predicted"], [])
        self.assertEqual(rows["mp3-identical"]["status"], "unsupported")


if __name__ == "__main__":
    unittest.main()
