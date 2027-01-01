import copy
import json
import os
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest import mock
import wave

import benchmark
import fixtures
import media_clock
import speech_fixtures


class SpeechSafetyTests(unittest.TestCase):
    def test_scratch_rejects_sources_nonempty_symlinks_and_checkout(self):
        with tempfile.TemporaryDirectory(prefix="soundskip-speech-safety-") as temporary:
            root = Path(temporary)
            source = root / "source"
            source.mkdir()
            occupied = root / "occupied"
            occupied.mkdir()
            (occupied / "keep.txt").write_text("do not overwrite")
            checkout = root / "checkout"
            checkout.mkdir()
            (checkout / ".git").write_text("gitdir: local-only-test")
            link = root / "link"
            link.symlink_to(source, target_is_directory=True)
            for output in (source, source / "child", root, occupied, checkout / "new", link):
                with self.subTest(output=output), self.assertRaises(ValueError):
                    speech_fixtures.scratch_directory(source, output)
            self.assertEqual((occupied / "keep.txt").read_text(), "do not overwrite")
            self.assertEqual(speech_fixtures.scratch_directory(source, root / "new"), root / "new")

    def test_manifest_rejects_hash_size_and_path_mismatches(self):
        with tempfile.TemporaryDirectory(prefix="soundskip-speech-manifest-") as temporary:
            root = Path(temporary)
            path = root / "manifest-entry.txt"
            path.write_text("local hash test")
            item = {"file": path.name, "size_bytes": path.stat().st_size, "sha256": fixtures.digest(path)}
            self.assertEqual(speech_fixtures.source_file(root, item), path)
            for change in ({"sha256": "0" * 64}, {"size_bytes": 0}, {"file": "../outside"},
                           {"file": "https://example.invalid/source.flac"}, {"file": str(path)}):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    speech_fixtures.source_file(root, dict(item, **change))

    def test_existing_corpus_layouts_need_no_local_manifest_or_notices(self):
        with tempfile.TemporaryDirectory(prefix="soundskip-speech-layout-") as temporary:
            root = Path(temporary)
            name = "6930-75918-0000.flac"
            archive = "LibriSpeech/test-clean/6930/75918/" + name
            path = root / archive
            path.parent.mkdir(parents=True)
            path.write_bytes(b"synthetic path and digest test, not audio")
            item = {"file": name, "archive_path": archive,
                    "size_bytes": path.stat().st_size, "sha256": fixtures.digest(path)}
            for source in (root, root / "LibriSpeech", root / "LibriSpeech/test-clean", path.parent):
                with self.subTest(source=source):
                    self.assertEqual(speech_fixtures.source_file(source, item), path)
                    self.assertFalse((source / "manifest.json").exists())
                    self.assertFalse((source / "NOTICE.md").exists())
            for archive_path in ("../outside", "LibriSpeech/test-clean/../../outside",
                                 "https://example.invalid/source.flac"):
                with self.subTest(archive_path=archive_path), self.assertRaises(ValueError):
                    speech_fixtures.source_file(root, dict(item, archive_path=archive_path))
            outside = root / "outside"
            outside.mkdir()
            (outside / name).symlink_to(path)
            with self.assertRaises(ValueError):
                speech_fixtures.source_file(outside, item)

    def test_committed_selection_is_minimal_and_deterministic(self):
        manifest = json.loads(speech_fixtures.SOURCE_MANIFEST.read_text())
        self.assertEqual(manifest["license"], "CC-BY-4.0")
        self.assertEqual(manifest["license_url"], "https://creativecommons.org/licenses/by/4.0/")
        self.assertNotIn("text_files", manifest)
        names = [entry["file"] for entry in manifest["audio_files"]]
        self.assertEqual(names, sorted(set(names)))
        self.assertEqual(len(names), 10)
        for entry in manifest["audio_files"]:
            self.assertEqual(set(entry), {"file", "archive_path", "size_bytes", "sha256"})
            self.assertRegex(entry["sha256"], r"^[0-9a-f]{64}$")
            self.assertGreater(entry["size_bytes"], 0)


SPEECH_SOURCE = os.environ.get("SOUNDSKIP_BENCH_SPEECH")
NATIVE_CLI = os.environ.get("SOUNDSKIP_BENCH_CLI")


@unittest.skipUnless(SPEECH_SOURCE and shutil.which("ffmpeg") and shutil.which("ffprobe"),
                     "set SOUNDSKIP_BENCH_SPEECH to the authorized local corpus and put ffmpeg/ffprobe on PATH")
class SpeechIntegrationTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temporary = tempfile.TemporaryDirectory(prefix="soundskip-speech-tests-")
        cls.root = Path(cls.temporary.name)
        cls.source = Path(SPEECH_SOURCE).resolve()
        cls.path = speech_fixtures.generate(cls.source, cls.root)
        cls.suite = benchmark.load_suite(cls.path)
        cls.provenance = json.loads((cls.root / "speech-provenance.json").read_text())
        cls.cases = {case["id"]: case for case in cls.suite["cases"]}
        cls.payloads = []
        run = benchmark.subprocess.run

        def record_run(*args, **kwargs):
            if "input" in kwargs:
                cls.payloads.append(json.loads(kwargs["input"]))
            return run(*args, **kwargs)

        with mock.patch.object(benchmark.subprocess, "run", side_effect=record_run):
            cls.acoustic = benchmark.evaluate(cls.path, "acoustic")
        cls.native = benchmark.evaluate(cls.path, "native", NATIVE_CLI) if NATIVE_CLI else None

    @classmethod
    def tearDownClass(cls):
        cls.temporary.cleanup()

    def test_checked_sources_notices_and_normalized_source_intervals(self):
        manifest = speech_fixtures.checked_manifest(self.source)
        expected = {item["file"]: item for item in manifest["audio_files"]}
        for record in self.provenance["sources"]:
            entry = expected[record["file"]]
            self.assertEqual(record["sha256"], entry["sha256"])
            self.assertEqual(fixtures.digest(speech_fixtures.source_file(self.source, entry)), record["sha256"])
            self.assertEqual(record["sizeBytes"], entry["size_bytes"])
        self.assertEqual((self.root / "speech-attribution.md").read_bytes(), speech_fixtures.ATTRIBUTION_NOTICE.read_bytes())
        self.assertFalse((self.root / "LICENSE.TXT").exists())
        self.assertEqual((self.root / "source-manifest.json").read_bytes(), speech_fixtures.SOURCE_MANIFEST.read_bytes())
        clips = self.provenance["clips"]
        reference_files = {span["file"] for span in clips["reference"]}
        for name in ("prefix", "replacement", "editorial", "unrelated"):
            self.assertTrue(reference_files.isdisjoint(span["file"] for span in clips[name]))
        self.assertEqual(sorted(expected)[:len(reference_files)], [span["file"] for span in clips["reference"]])
        decoded = {}
        for name in reference_files:
            decoded[name] = fixtures.command([
                "ffmpeg", "-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe",
                "-i", str(speech_fixtures.source_file(self.source, expected[name])), "-ar", "8000", "-ac", "1", "-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"
            ])
        expected_reference = b"".join(decoded[name] for name in sorted(reference_files))[:15000 * 8 * 2]
        with wave.open(str(self.root / "speech-reference.wav"), "rb") as wav:
            self.assertEqual((wav.getnchannels(), wav.getsampwidth(), wav.getframerate(), wav.getnframes()),
                             (1, 2, 8000, 120000))
            self.assertEqual(wav.readframes(wav.getnframes()), expected_reference)
        for spans in clips.values():
            for span in spans:
                self.assertEqual(span["sha256"], expected[span["file"]]["sha256"])
                self.assertEqual(span["originalEndSample"], span["normalizedEndSample"] * 2)
                self.assertGreater(span["normalizedEndSample"], span["normalizedStartSample"])

    def test_hash_tampering_fails_before_output(self):
        with tempfile.TemporaryDirectory(prefix="soundskip-speech-tamper-") as temporary:
            root = Path(temporary)
            source = root / "source"
            source.mkdir()
            for entry in speech_fixtures.checked_manifest(self.source)["audio_files"]:
                shutil.copyfile(speech_fixtures.source_file(self.source, entry), source / entry["file"])
            filename = self.provenance["sources"][0]["file"]
            with (source / filename).open("ab") as output:
                output.write(b"corrupt")
            with self.assertRaisesRegex(ValueError, "source hash or size mismatch"):
                speech_fixtures.generate(source, root / "output")
            self.assertFalse((root / "output").exists())

    def test_reproducible_generation_and_no_in_place_overwrite(self):
        with tempfile.TemporaryDirectory(prefix="soundskip-speech-repeat-") as temporary:
            other = Path(temporary)
            second = speech_fixtures.generate(self.source, other)
            self.assertEqual(self.path.read_bytes(), second.read_bytes())
            self.assertEqual({p.name: fixtures.digest(p) for p in self.root.iterdir()},
                             {p.name: fixtures.digest(p) for p in other.iterdir()})
        before = fixtures.digest(self.path)
        with self.assertRaisesRegex(ValueError, "empty"):
            speech_fixtures.generate(self.source, self.root)
        self.assertEqual(fixtures.digest(self.path), before)

    def test_controlled_labels_and_worker_isolation(self):
        self.assertEqual(self.suite["authorization"]["kind"], "authorized-derived-speech")
        self.assertEqual(len(self.suite["episodeKey"]), 64)
        self.assertEqual(self.provenance["kind"], "controlled-splice")
        self.assertIn("no real advertisements", self.provenance["labelNote"])
        for case in self.suite["cases"]:
            self.assertTrue(case["id"].startswith("speech-"))
            self.assertEqual(case["provenance"]["kind"], "controlled-splice")
            self.assertIn(case["id"], self.provenance["modifications"])
        self.assertEqual(self.cases["speech-identical"]["truth"]["sponsor"], [[6000, 9000]])
        self.assertEqual(self.cases["speech-short-replacement"]["truth"]["sponsor"], [[6000, 7800]])
        self.assertEqual(self.cases["speech-editorial-in-gap"]["truth"]["editorial"],
                         [[0, 6000], [7000, 8000], [9000, 15000]])
        for name in ("speech-no-fill", "speech-mp3-no-fill"):
            self.assertEqual(self.cases[name]["truth"]["sponsor"], [])
            self.assertEqual(len(self.cases[name]["truth"]["emptyBreaks"]), 1)
        self.assertEqual(len(self.payloads), len(self.suite["cases"]))
        for payload in self.payloads:
            self.assertEqual(set(payload["case"]), {"format", "reference", "local", "marks"})
            self.assertNotIn("authorization", payload)
        changed = copy.deepcopy(self.suite)
        changed["cases"][0]["provenance"]["kind"] = "human-manual"
        invalid = self.root / "invalid.json"
        try:
            invalid.write_text(json.dumps(changed))
            with self.assertRaises(ValueError):
                benchmark.load_suite(invalid)
        finally:
            invalid.unlink(missing_ok=True)

    def test_actual_mp3_encoding_and_frame_preservation(self):
        for name in ("speech-reencoded", "speech-reencoded-shift", "speech-reencoded-duplicate", "speech-reencoded-unrelated"):
            edit = self.provenance["modifications"][name]
            info = json.loads(fixtures.command([
                "ffprobe", "-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name",
                "-of", "json", str(self.root / edit["encoded"]["path"])
            ]))
            self.assertEqual(info["streams"][0]["codec_name"], "mp3")
            self.assertEqual(fixtures.digest(self.root / edit["encoded"]["path"]), edit["encoded"]["sha256"])
            self.assertNotEqual(self.cases[name]["local"]["sha256"], self.cases[edit["sourceCase"]]["local"]["sha256"])
        reference = self.root / self.provenance["frameReference"]["file"]["path"]
        packets = json.loads(fixtures.command([
            "ffprobe", "-v", "error", "-select_streams", "a:0", "-show_packets",
            "-show_entries", "packet=pos,size", "-of", "json", str(reference)
        ]))["packets"]
        data = reference.read_bytes()
        frames = [data[int(p["pos"]):int(p["pos"]) + int(p["size"])] for p in packets]
        self.assertEqual(b"".join(frames), data)
        self.assertEqual(len(frames), self.provenance["frameReference"]["frameCount"])
        for case in self.suite["cases"]:
            if "frame-preserving" in case["tags"]:
                ranges = self.provenance["modifications"][case["id"]]["referenceFrameRanges"]
                expected = b"".join(b"".join(frames[start:end]) for start, end in ranges)
                self.assertEqual((self.root / case["local"]["path"]).read_bytes(), expected)
        independent = self.cases["speech-mp3-independent-encode"]
        path = self.root / independent["local"]["path"]
        self.assertEqual(media_clock.inspect(path, "mp3"), media_clock.inspect(reference, "mp3"))
        self.assertNotEqual(independent["local"]["sha256"], independent["reference"]["sha256"])
        self.assertEqual(independent["truth"]["sponsor"], [[6008, 9012]])

    def test_acoustic_safety_and_honest_codec_outcomes(self):
        rows = {row["id"]: row for row in self.acoustic["rows"]}
        self.assertEqual(self.acoustic["totals"]["errors"], 0)
        for name, predicted in (("speech-identical", [[6000, 9000]]),
                                ("speech-prefix-shift", [[6600, 9600]]),
                                ("speech-short-replacement", [[6000, 7800]])):
            self.assertEqual(rows[name]["predicted"], predicted)
        for name in ("speech-anchor-edit", "speech-duplicate", "speech-unrelated",
                     "speech-reencoded-duplicate", "speech-reencoded-unrelated"):
            self.assertEqual(rows[name]["status"], "abstain", name)
            self.assertEqual(rows[name]["predicted"], [])
        self.assertEqual(rows["speech-no-fill"]["predicted"], [])
        self.assertEqual(rows["speech-no-fill"]["metrics"]["editorialLossMs"], 0)
        self.assertEqual(rows["speech-editorial-in-gap"]["metrics"]["editorialLossMs"], 1000)
        for name in ("speech-reencoded", "speech-reencoded-shift"):
            row = rows[name]
            self.assertIn(row["status"], ("resolved", "abstain"))
            if row["status"] == "resolved":
                self.assertEqual(len(row["metrics"]["boundaryErrors"]), 1)
                self.assertLessEqual(abs(row["metrics"]["boundaryErrors"][0]["startErrorMs"]), 20)
                self.assertLessEqual(abs(row["metrics"]["boundaryErrors"][0]["endErrorMs"]), 20)
                self.assertEqual(row["metrics"]["editorialLossMs"], 0)
            else:
                self.assertEqual(row["predicted"], [])
                self.assertEqual(row["metrics"]["sponsorMissMs"], 3000)
        self.assertEqual(rows["speech-mp3-identical"]["status"], "unsupported")

    def test_native_exact_boundaries_no_fill_and_editorial_hazard(self):
        if self.native is None:
            self.skipTest("set SOUNDSKIP_BENCH_CLI to the freshly built native executable")
        self.assertEqual(self.native["totals"]["errors"], 0)
        rows = {row["id"]: row for row in self.native["rows"]}
        for name in ("speech-identical", "speech-prefix-shift", "speech-short-replacement",
                     "speech-mp3-identical", "speech-mp3-prefix-shift", "speech-mp3-short-ad"):
            row = rows[name]
            self.assertEqual(row["status"], "resolved", name)
            self.assertEqual(row["predicted"], self.cases[name]["truth"]["sponsor"])
            self.assertEqual(row["metrics"]["boundaryErrors"][0]["startErrorMs"], 0)
            self.assertEqual(row["metrics"]["boundaryErrors"][0]["endErrorMs"], 0)
        for name in ("speech-no-fill", "speech-mp3-no-fill"):
            self.assertEqual(rows[name]["status"], "resolved")
            self.assertEqual(rows[name]["predicted"], [])
            self.assertEqual(rows[name]["metrics"]["editorialLossMs"], 0)
        for name in ("speech-anchor-edit", "speech-duplicate", "speech-unrelated", "speech-reencoded",
                     "speech-reencoded-shift", "speech-reencoded-duplicate", "speech-reencoded-unrelated",
                     "speech-mp3-duplicate", "speech-mp3-reversed", "speech-mp3-anchor-edit", "speech-mp3-independent-encode"):
            self.assertEqual(rows[name]["status"], "abstain", name)
            self.assertEqual(rows[name]["predicted"], [])
        self.assertEqual(rows["speech-editorial-in-gap"]["metrics"]["editorialLossMs"], 1000)
        self.assertEqual(rows["speech-mp3-editorial-in-gap"]["metrics"]["editorialLossMs"], 1045)


if __name__ == "__main__":
    unittest.main()
