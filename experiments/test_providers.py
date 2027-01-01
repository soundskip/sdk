import contextlib
import hashlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from experiments import providers


class ProviderAdapterTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name) / "metadata.json"
        self.options = dict(
            provider="caller-supplied-provider", artifact_id="local-artifact-1",
            records_pointer="/records", start_pointer="/start", end_pointer="/end",
            label_pointer="/kind", unit="ms")

    def load(self, document=None, raw=None, **overrides):
        if raw is None:
            raw = json.dumps(document if document is not None else {
                "records": [{"start": 1000, "end": 2000, "kind": "ad"}]
            }).encode("utf-8")
        self.path.write_bytes(raw)
        return providers.load_provider_assertions(self.path, **(self.options | overrides))

    def test_assertions_preserve_source_and_stay_non_authoritative(self):
        raw = b'{"records": [{"start":1000,"end":2000,"kind":"ad","extra":"retain"}]}\n'
        result = self.load(raw=raw)
        self.assertEqual(result["evidence_type"], "provider_assertion")
        self.assertIs(result["authoritative"], False)
        self.assertEqual(result["artifact_match"], "unverified")
        self.assertEqual(result["artifact_id"], "local-artifact-1")
        self.assertEqual(result["provider"], "caller-supplied-provider")
        self.assertEqual(result["source"]["sha256"], hashlib.sha256(raw).hexdigest())
        self.assertEqual(result["source"]["path"], str(self.path.resolve()))
        self.assertEqual(result["source"]["json_text"], raw.decode())
        self.assertEqual(result["source"]["mapping"], {
            key: value for key, value in self.options.items()
            if key not in ("provider", "artifact_id")})
        self.assertEqual(result["assertions"], [{
            "source_pointer": "/records/0", "asserted_start_ms": 1000,
            "asserted_end_ms": 2000, "asserted_label": "ad"}])
        self.assertTrue({"labels", "human_labels", "skip", "skip_intervals"}.isdisjoint(result))
        json.dumps(result, allow_nan=False)

    def test_seconds_are_converted_without_float_rounding(self):
        result = self.load(raw=b'{"records":[{"start":0.001,"end":1.234,"kind":"break"}]}',
                           unit="s")
        assertion = result["assertions"][0]
        self.assertEqual((assertion["asserted_start_ms"], assertion["asserted_end_ms"]),
                         (1, 1234))
        self.assertEqual(assertion["asserted_label"], "break")
        zero = self.load(raw=b'{"records":[{"start":0e999999999999999999,"end":1,"kind":"x"}]}',
                         unit="s")
        self.assertEqual(zero["assertions"][0]["asserted_start_ms"], 0)

    def test_json_pointer_escaping_nested_arrays_and_root_records(self):
        result = self.load([{"a/b": [{"~start": 1, "end": 2}], "kind": "unknown"}],
                           records_pointer="", start_pointer="/a~1b/0/~0start",
                           end_pointer="/a~1b/0/end")
        self.assertEqual(result["assertions"][0]["source_pointer"], "/0")
        self.assertEqual(result["assertions"][0]["asserted_start_ms"], 1)

    def test_empty_array_does_not_claim_no_ads(self):
        result = self.load({"records": []})
        self.assertEqual(result["assertions"], [])
        self.assertIs(result["authoritative"], False)

    def test_overlaps_duplicates_and_unknown_labels_are_not_rewritten(self):
        record = {"start": 1, "end": 3, "kind": "provider-specific-unknown"}
        result = self.load({"records": [record, record, {**record, "start": 2}]})
        self.assertEqual(len(result["assertions"]), 3)
        self.assertEqual(result["assertions"][0]["asserted_label"], record["kind"])

    def test_bad_record_rejects_whole_import(self):
        with self.assertRaisesRegex(providers.ProviderInputError, "record 1"):
            self.load({"records": [{"start": 1, "end": 2, "kind": "ad"},
                                   {"start": 2, "kind": "ad"}]})

    def test_invalid_timestamps(self):
        values = [True, False, "1", None, [], {}, -1, 0.1,
                  providers.MAX_TIMESTAMP_MS + 1]
        for value in values:
            with self.subTest(value=value), self.assertRaises(providers.ProviderInputError):
                self.load({"records": [{"start": value, "end": 2000, "kind": "ad"}]})
        for start, end in [(1, 1), (2, 1)]:
            with self.subTest(start=start, end=end), self.assertRaises(providers.ProviderInputError):
                self.load({"records": [{"start": start, "end": end, "kind": "ad"}]})

    def test_exact_decimal_validation_does_not_round_into_valid_timestamps(self):
        for number in ["1.00000000000000000000000000000000000001", "1e-1000000"]:
            raw = ('{"records":[{"start":' + number + ',"end":2,"kind":"ad"}]}').encode()
            with self.subTest(number=number), self.assertRaises(providers.ProviderInputError):
                self.load(raw=raw)
        with self.assertRaises(providers.ProviderInputError):
            self.load(raw=b'{"records":[{"start":0.0001,"end":1,"kind":"ad"}]}', unit="s")

    def test_timestamp_safe_integer_limit(self):
        limit = providers.MAX_TIMESTAMP_MS
        result = self.load({"records": [{"start": limit - 1, "end": limit, "kind": "x"}]})
        self.assertEqual(result["assertions"][0]["asserted_end_ms"], limit)
        with self.assertRaises(providers.ProviderInputError):
            self.load({"records": [{"start": 0, "end": limit, "kind": "x"}]}, unit="s")

    def test_bad_json_is_rejected(self):
        for raw in [b'{} trailing', b'{"a":1,"a":2}', b'\xff',
                    b'{"records": [], "x": NaN}', b'{"x": Infinity}',
                    b'{"x": -Infinity}', b'{"x": 1e999999999999999999999999}',
                    b'[' * 2000 + b'0' + b']' * 2000]:
            with self.subTest(raw=raw[:50]), self.assertRaises(providers.ProviderInputError):
                self.load(raw=raw)

    def test_records_and_labels_must_have_explicit_shapes(self):
        for document in [{}, {"records": {}}, {"records": [None]},
                         {"records": [{"start": 0, "end": 1, "kind": " "}]},
                         {"records": [{"start": 0, "end": 1, "kind": 1}]}]:
            with self.subTest(document=document), self.assertRaises(providers.ProviderInputError):
                self.load(document)

    def test_bad_mappings_fail_even_with_empty_records(self):
        for options in [dict(unit="auto"), dict(provider=""), dict(artifact_id=""),
                        dict(records_pointer="records"), dict(start_pointer="/bad~2escape"),
                        dict(end_pointer=None), dict(label_pointer="/unfinished~")]:
            with self.subTest(options=options), self.assertRaises(providers.ProviderInputError):
                self.load({"records": []}, **options)

    def test_noncanonical_or_out_of_bounds_array_indices_are_rejected(self):
        for pointer in ["/a/01/start", "/a/-/start", "/a/2/start", "/a/-1/start",
                        "/a/" + "9" * 5000 + "/start"]:
            with self.subTest(pointer=pointer[:30]), self.assertRaises(providers.ProviderInputError):
                self.load({"records": [{"a": [{"start": 0}], "end": 1, "kind": "ad"}]},
                          start_pointer=pointer)

    def test_urls_media_and_network_paths_are_rejected_before_open(self):
        paths = ["https://example.invalid/media.mp3", "http://example.invalid/meta.json",
                 "file:///tmp/meta.json", "data:application/json,{}", "ftp://host/meta.json",
                 "//host/share/meta.json", "\\\\host\\share\\meta.json", "episode.mp3", "clip.wav"]
        with mock.patch.object(Path, "open", side_effect=AssertionError("must not open")), \
                mock.patch("socket.socket", side_effect=AssertionError("must not connect")):
            for path in paths:
                with self.subTest(path=path), self.assertRaises(providers.ProviderInputError):
                    providers.load_provider_assertions(path, **self.options)

    def test_urls_inside_metadata_remain_inert(self):
        with mock.patch("socket.socket", side_effect=AssertionError("must not connect")):
            result = self.load({"media_url": "https://example.invalid/episode.mp3",
                                "records": [{"start": 0, "end": 1, "kind": "ad"}]})
        self.assertIn("https://example.invalid/episode.mp3", result["source"]["json_text"])

    def test_file_and_record_limits(self):
        with mock.patch.object(providers, "MAX_SOURCE_BYTES", 10):
            with self.assertRaisesRegex(providers.ProviderInputError, "4 MiB"):
                self.load(raw=b" " * 11)
        with mock.patch.object(providers, "MAX_RECORDS", 1):
            with self.assertRaises(providers.ProviderInputError):
                self.load({"records": [{}, {}]})
        self.path.unlink()
        with self.assertRaises(providers.ProviderInputError):
            providers.load_provider_assertions(self.path, **self.options)
        self.path.mkdir()
        with self.assertRaises(providers.ProviderInputError):
            providers.load_provider_assertions(self.path, **self.options)

    def test_cli_only_emits_provider_evidence(self):
        self.load()
        args = [str(self.path), "--provider", "Omny (caller claim)", "--artifact-id", "fixture",
                "--records-pointer", "/records", "--start-pointer", "/start",
                "--end-pointer", "/end", "--label-pointer", "/kind", "--unit", "ms"]
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(providers.main(args), 0)
        self.assertEqual(json.loads(output.getvalue())["evidence_type"], "provider_assertion")
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
            providers.main(["https://example.invalid/meta.json"] + args[1:])
        self.assertEqual(error.exception.code, 2)


class ProviderMarkerTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.path = Path(self.directory.name) / "markers.json"

    def load(self, document=None, *, raw=None, provider="omny"):
        self.path.write_bytes(raw if raw is not None else json.dumps(document).encode())
        return providers.load_provider_markers(
            self.path, provider=provider, artifact_id="synthetic-local-artifact")

    def test_omny_observed_shape_preserves_exact_offsets_without_intervals(self):
        result = self.load({
            "DurationSeconds": 120.123,
            "Monetization": {"PreRoll": True, "PostRoll": True,
                             "MidRolls": ["00:00:42.1234567"]},
            "AdMarkers": [
                {"Offset": "00:00:00", "MaxNumberOfAds": 2, "AdMarkerType": "PreRoll"},
                {"Offset": "00:00:42.1234567", "MaxNumberOfAds": 3,
                 "AdMarkerType": "MidRoll"},
                {"Offset": "00:02:00.1230000", "MaxNumberOfAds": 2,
                 "AdMarkerType": "PostRoll"}]})
        self.assertEqual(result["schema"], "soundskip-provider-markers-v1")
        self.assertEqual(result["evidence_type"], "provider_assertion")
        self.assertIs(result["authoritative"], False)
        self.assertEqual(result["artifact_match"], "unverified")
        self.assertEqual(result["source_clock"]["playback_alignment"], "unverified")
        self.assertEqual(result["markers"], [
            {"source_pointer": "/AdMarkers/0", "asserted_position": "00:00:00",
             "asserted_marker_type": "PreRoll"},
            {"source_pointer": "/AdMarkers/1", "asserted_position": "00:00:42.1234567",
             "asserted_marker_type": "MidRoll"},
            {"source_pointer": "/AdMarkers/2", "asserted_position": "00:02:00.1230000",
             "asserted_marker_type": "PostRoll"}])
        self.assertTrue({"assertions", "labels", "skip_intervals"}.isdisjoint(result))
        self.assertEqual(result["source"]["json_text"], self.path.read_text())
        self.assertEqual(result["source"]["sha256"],
                         hashlib.sha256(self.path.read_bytes()).hexdigest())
        self.assertEqual(result["source"]["path"], str(self.path.resolve()))

    def test_art19_observed_shape_preserves_empty_pods_and_null_position(self):
        result = self.load(raw=b'''{"content":{"duration":123.45678},"ad_pods":[
            {"id":"synthetic-empty","ads":[],"start_position":0.0},
            {"id":"synthetic-mid","ads":[{"id":"synthetic-ad","segments":[
                {"duration":17.12345,"id":"synthetic-segment","media":{"mp3":{
                    "url":"https://example.invalid/ad.mp3","content_type":"audio/mpeg"}}}
            ]}],"start_position":42.01230},
            {"id":"synthetic-unpositioned","ads":[{"id":"synthetic-tail-ad","segments":[
                {"duration":5.43210,"id":"synthetic-tail-segment","media":{"mp3":{
                    "url":"https://example.invalid/tail.mp3","content_type":"audio/mpeg"}}}
            ]}],"start_position":null}]}''',
                           provider="art19")
        self.assertEqual(result["markers"], [
            {"source_pointer": "/ad_pods/0", "asserted_position": "0.0"},
            {"source_pointer": "/ad_pods/1", "asserted_position": "42.01230"},
            {"source_pointer": "/ad_pods/2", "asserted_position": None}])
        self.assertEqual(result["source_clock"]["playback_alignment"], "unverified")
        self.assertEqual(result["source_clock"]["unit"], "unspecified")
        self.assertIs(result["authoritative"], False)
        json.dumps(result, allow_nan=False)

    def test_markers_keep_source_order_duplicates_and_unknown_types(self):
        marker = {"Offset": "00:00:07", "AdMarkerType": "Unknown"}
        result = self.load({"AdMarkers": [marker, marker,
                           {"Offset": "00:00:01", "AdMarkerType": "MidRoll"}]})
        self.assertEqual([m["asserted_position"] for m in result["markers"]],
                         ["00:00:07", "00:00:07", "00:00:01"])
        self.assertEqual(result["markers"][0]["asserted_marker_type"], "Unknown")

    def test_empty_markers_do_not_claim_no_ads(self):
        for provider, key in [("omny", "AdMarkers"), ("art19", "ad_pods")]:
            with self.subTest(provider=provider):
                result = self.load({key: []}, provider=provider)
                self.assertEqual(result["markers"], [])
                self.assertIs(result["authoritative"], False)

    def test_missing_markers_never_fall_back_to_duration_or_monetization(self):
        for provider, document in [
                ("omny", {"DurationSeconds": 100, "Monetization": {"PreRoll": True}}),
                ("art19", {"content": {"duration": 100}}), ("unknown", {})]:
            with self.subTest(provider=provider), self.assertRaises(providers.ProviderInputError):
                self.load(document, provider=provider)

    def test_invalid_marker_rejects_entire_import(self):
        bad_offsets = [None, True, 1, "", "00:60:00", "00:00:60", "1:00:00",
                       "00:00:01.12345678", "00:00:01 trailing"]
        for offset in bad_offsets:
            with self.subTest(offset=offset), self.assertRaisesRegex(
                    providers.ProviderInputError, "record 1"):
                self.load({"AdMarkers": [{"Offset": "00:00:00", "AdMarkerType": "PreRoll"},
                           {"Offset": offset, "AdMarkerType": "MidRoll"}]})
        for record in [None, {}, {"Offset": "00:00:00", "AdMarkerType": " "}]:
            with self.subTest(record=record), self.assertRaises(providers.ProviderInputError):
                self.load({"AdMarkers": [record]})
        for position in [True, "12.5", -1, [], {}]:
            with self.subTest(position=position), self.assertRaises(providers.ProviderInputError):
                self.load({"ad_pods": [{"start_position": position}]}, provider="art19")
        with self.assertRaises(providers.ProviderInputError):
            self.load({"ad_pods": [{"ads": []}]}, provider="art19")

    def test_marker_import_uses_local_json_safety_checks(self):
        with mock.patch("socket.socket", side_effect=AssertionError("must not connect")):
            self.load({"AdMarkers": [], "AudioUrl": "https://example.invalid/clip.mp3",
                       "WaveformUrl": "https://example.invalid/waveform"})
        for raw in [b'{"AdMarkers":[],"AdMarkers":[]}', b'{"ad_pods":[],"x":NaN}', b'\xff']:
            with self.subTest(raw=raw), self.assertRaises(providers.ProviderInputError):
                self.load(raw=raw)
        for path in ["https://example.invalid/meta.json", "clip.mp3", "//host/meta.json"]:
            with mock.patch.object(Path, "open", side_effect=AssertionError("must not open")), \
                    self.subTest(path=path), self.assertRaises(providers.ProviderInputError):
                providers.load_provider_markers(path, provider="omny", artifact_id="fixture")
        with mock.patch.object(providers, "MAX_RECORDS", 0), \
                self.assertRaises(providers.ProviderInputError):
            self.load({"AdMarkers": [{"Offset": "00:00:00", "AdMarkerType": "PreRoll"}]})
        with mock.patch.object(providers, "MAX_SOURCE_BYTES", 10), \
                self.assertRaises(providers.ProviderInputError):
            self.load({"AdMarkers": []})
        with self.assertRaises(providers.ProviderInputError):
            providers.load_provider_markers(self.path, provider="omny", artifact_id=" ")

    def test_marker_cli_rejects_generic_mapping_flags(self):
        self.load({"AdMarkers": []})
        args = [str(self.path), "--provider", "omny", "--artifact-id", "fixture", "--markers"]
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(providers.main(args), 0)
        self.assertEqual(json.loads(output.getvalue())["markers"], [])
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
            providers.main(args + ["--unit", "s"])
        self.assertEqual(error.exception.code, 2)


if __name__ == "__main__":
    unittest.main()
