#!/usr/bin/env python3
"""Create controlled speech splices from an authorized local corpus, in empty scratch only."""

import argparse
import array
import hashlib
import json
from pathlib import Path
import platform
import shutil
import sys

import fixtures
import media_clock

SOURCE_MANIFEST = Path(__file__).with_name("librispeech-test-clean.json")
ATTRIBUTION_NOTICE = Path(__file__).with_name("speech-attribution.md")
RATE = fixtures.RATE
SAMPLES_PER_MS = RATE // 1000
LABEL_NOTE = ("Controlled benchmark substitute-sponsor labels only; the supplied read speech "
              "contains no real advertisements. No human listening labels or real DAI evidence.")


def scratch_directory(source, output):
    source, output = Path(source).resolve(), Path(output)
    if output.is_symlink():
        raise ValueError("output must not be a symlink")
    output = output.resolve()
    if output == source or output.is_relative_to(source) or source.is_relative_to(output):
        raise ValueError("scratch output and source corpus must be separate")
    if any((parent / ".git").exists() for parent in (output, *output.parents)):
        raise ValueError("derived audio must stay outside Git checkouts")
    if output.exists() and (not output.is_dir() or any(output.iterdir())):
        raise ValueError("scratch output directory must be empty")
    return output


def source_file(root, item):
    name = item["file"]
    if not isinstance(name, str) or Path(name).name != name or name in ("", ".", ".."):
        raise ValueError("manifest files must be plain local filenames")
    candidates = [name]
    if "archive_path" in item:
        archive = item["archive_path"]
        if not isinstance(archive, str) or not archive.startswith("LibriSpeech/test-clean/") or ".." in Path(archive).parts:
            raise ValueError("invalid test-clean archive path")
        candidates.extend((archive, archive.removeprefix("LibriSpeech/"),
                           archive.removeprefix("LibriSpeech/test-clean/")))
    path = None
    for relative in candidates:
        candidate = (root / relative).resolve()
        if not candidate.is_relative_to(root):
            raise ValueError("source must be a regular file inside the corpus")
        if candidate.is_file():
            path = candidate
            break
    if path is None:
        raise ValueError("source must be a regular file inside the corpus: " + name)
    if path.stat().st_size != item["size_bytes"] or fixtures.digest(path) != item["sha256"]:
        raise ValueError("source hash or size mismatch: " + name)
    return path


def checked_manifest(source):
    manifest = json.loads(SOURCE_MANIFEST.read_text())
    if manifest.get("license") != "CC-BY-4.0":
        raise ValueError("this generator requires the CC-BY-4.0 speech selection")
    entries = manifest["audio_files"]
    names = [item["file"] for item in entries]
    if not entries or len(names) != len(set(names)):
        raise ValueError("manifest needs unique audio filenames")
    for item in entries:
        if Path(item["file"]).suffix.lower() != ".flac":
            raise ValueError("only local FLAC speech is accepted")
        source_file(source, item)
    return manifest


def normalized_sources(source, manifest):
    records = []
    for item in sorted(manifest["audio_files"], key=lambda entry: entry["file"]):
        path = source_file(source, item)
        info = json.loads(fixtures.command([
            "ffprobe", "-v", "error", "-protocol_whitelist", "file,pipe", "-select_streams", "a:0",
            "-show_entries", "stream=sample_rate,channels,bits_per_raw_sample", "-of", "json", str(path)
        ]))["streams"][0]
        pcm = fixtures.command([
            "ffmpeg", "-nostdin", "-v", "error", "-protocol_whitelist", "file,pipe", "-i", str(path),
            "-map", "0:a:0", "-ar", str(RATE), "-ac", "1", "-c:a", "pcm_s16le", "-f", "s16le", "pipe:1"
        ])
        samples = array.array("h")
        samples.frombytes(pcm)
        if sys.byteorder != "little":
            samples.byteswap()
        records.append({"file": item["file"], "sha256": item["sha256"],
                        "archivePath": item["archive_path"], "sizeBytes": item["size_bytes"],
                        "originalSampleRate": int(info["sample_rate"]),
                        "originalChannels": info["channels"],
                        "normalizedSampleCount": len(samples),
                        "normalizedPcmSha256": hashlib.sha256(pcm).hexdigest(), "samples": samples})
    return records


def take(records, duration_ms):
    needed = duration_ms * SAMPLES_PER_MS
    samples, spans = array.array("h"), []
    for record in records:
        count = min(needed - len(samples), len(record["samples"]))
        if count:
            spans.append({"file": record["file"], "sha256": record["sha256"],
                          "normalizedStartSample": 0, "normalizedEndSample": count,
                          "originalStartSample": 0,
                          "originalEndSample": count * record["originalSampleRate"] // RATE,
                          "outputStartSample": len(samples), "outputEndSample": len(samples) + count})
            samples.extend(record["samples"][:count])
        if len(samples) == needed:
            return samples, spans
    raise ValueError("not enough separate supplied speech for a controlled recipe")


def truth(duration, sponsors, empty=()):
    editorial, cursor = [], 0
    for start, end in sponsors:
        if cursor < start:
            editorial.append([cursor, start])
        cursor = end
    if cursor < duration:
        editorial.append([cursor, duration])
    return {"durationMs": duration, "sponsor": sponsors, "editorial": editorial, "emptyBreaks": list(empty)}


def generate(source, output):
    source = Path(source).resolve()
    root = scratch_directory(source, output)
    manifest = checked_manifest(source)
    if not shutil.which("ffmpeg") or not shutil.which("ffprobe"):
        raise ValueError("ffmpeg and ffprobe must be available on PATH")
    records = normalized_sources(source, manifest)
    reference, reference_spans = take(records, 15000)
    used = {span["file"] for span in reference_spans}
    separate = [record for record in records if record["file"] not in used]
    if len(separate) < 4:
        raise ValueError("need separate source files for prefix, replacement, editorial and unrelated speech")
    clips = {"reference": (reference, reference_spans)}
    for name, selected, duration in (("prefix", separate[:1], 600),
                                      ("replacement", separate[1:2], 1800),
                                      ("editorial", separate[2:3], 1000),
                                      ("unrelated", separate[3:], 15000)):
        clips[name] = take(selected, duration)

    root.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(SOURCE_MANIFEST, root / "source-manifest.json")
    shutil.copyfile(ATTRIBUTION_NOTICE, root / "speech-attribution.md")
    ref = root / "speech-reference.wav"
    fixtures.write_wav(ref, reference)
    provenance = {"kind": "controlled-splice", "labeler": "deterministic speech splice generator",
                  "method": LABEL_NOTE, "record": "speech-provenance.json"}
    recipes = [
        ("identical", [("reference", 0, 15000)], [[6000, 9000]], []),
        ("prefix-shift", [("prefix", 0, 600), ("reference", 0, 15000)], [[6600, 9600]], []),
        ("short-replacement", [("reference", 0, 6000), ("replacement", 0, 1800),
                               ("reference", 9000, 15000)], [[6000, 7800]], []),
        ("no-fill", [("reference", 0, 6000), ("reference", 9000, 15000)], [], [6000]),
        ("editorial-in-gap", [("reference", 0, 7000), ("editorial", 0, 1000),
                              ("reference", 8000, 15000)], [[6000, 7000], [8000, 9000]], []),
        ("anchor-edit", [("reference", 0, 5000), ("editorial", 0, 1000),
                         ("reference", 6000, 15000)], [[6000, 9000]], []),
        ("duplicate", [("reference", 0, 15000), ("reference", 0, 15000)],
         [[6000, 9000], [21000, 24000]], []),
        ("unrelated", [("unrelated", 0, 15000)], [], []),
    ]
    cases, edits = [], {}
    for name, pieces, sponsors, empty in recipes:
        samples = array.array("h")
        for clip, start, end in pieces:
            samples.extend(clips[clip][0][start * SAMPLES_PER_MS:end * SAMPLES_PER_MS])
        path = root / ("speech-" + name + ".wav")
        fixtures.write_wav(path, samples)
        case = {"id": "speech-" + name, "clock": "decoded-pcm-ms", "format": "wav",
                "reference": fixtures.file_ref(ref, root), "local": fixtures.file_ref(path, root),
                "marks": [{"startMs": 6000, "endMs": 9000}],
                "truth": truth(len(samples) // SAMPLES_PER_MS, sponsors, empty),
                "tags": ["controlled-splice", "controlled-substitute-sponsor", name],
                "provenance": dict(provenance)}
        cases.append(case)
        edits[case["id"]] = {"pieces": [{"clip": clip, "startMs": start, "endMs": end}
                                       for clip, start, end in pieces],
                              "labelNote": LABEL_NOTE}

    originals = {case["id"]: case for case in cases}
    for suffix, original in (("reencoded", "identical"), ("reencoded-shift", "prefix-shift"),
                              ("reencoded-duplicate", "duplicate"), ("reencoded-unrelated", "unrelated")):
        original = originals["speech-" + original]
        encoded, decoded = root / ("speech-" + suffix + ".mp3"), root / ("speech-" + suffix + ".wav")
        fixtures.transcode(root / original["local"]["path"], encoded)
        fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(encoded),
                          "-ar", str(RATE), "-ac", "1", "-c:a", "pcm_s16le", str(decoded)])
        case = dict(original, id="speech-" + suffix, local=fixtures.file_ref(decoded, root),
                    tags=["controlled-splice", "controlled-substitute-sponsor", "actual-mp3-roundtrip"])
        cases.append(case)
        edits[case["id"]] = {"sourceCase": original["id"], "encoded": fixtures.file_ref(encoded, root),
                              "modification": "Encode libmp3lame 96k mono 44100 Hz, reservoir off, Xing on; decode mono s16 8000 Hz.",
                              "labelNote": LABEL_NOTE}

    native_cases = fixtures.mp3_cases(root, ref, provenance)
    frame_count = int(json.loads(fixtures.command([
        "ffprobe", "-v", "error", "-select_streams", "a:0", "-count_packets",
        "-show_entries", "stream=nb_read_packets", "-of", "json", str(root / "reference-frames.mp3")
    ]))["streams"][0]["nb_read_packets"])
    frame_recipes = {
        "mp3-identical": [[0, frame_count]],
        "mp3-prefix-shift": [[0, 23], [0, frame_count]],
        "mp3-short-ad": [[0, 230], [230, 275], [345, frame_count]],
        "mp3-empty": [[0, 230], [345, frame_count]],
        "mp3-editorial-in-gap": [[0, frame_count]],
        "mp3-duplicate": [[0, frame_count], [0, frame_count]],
        "mp3-reversed": [[345, frame_count], [230, 345], [0, 230]],
        "mp3-anchor-edit": [[0, 222], [230, 238], [230, 345], [345, frame_count]],
    }
    for case in native_cases:
        old_name = case["id"]
        case["id"] = "speech-" + ("mp3-no-fill" if old_name == "mp3-empty" else old_name)
        local = root / case["local"]["path"]
        renamed = root / (case["id"] + ".mp3")
        local.rename(renamed)
        case["local"] = fixtures.file_ref(renamed, root)
        case["tags"] = ["controlled-splice", "controlled-substitute-sponsor", "frame-preserving", old_name]
        edits[case["id"]] = {"helperRecipe": old_name, "source": case["reference"],
                              "referenceFrameRanges": frame_recipes[old_name],
                              "controlledEditorialFrameRanges": [[260, 300]] if old_name == "mp3-editorial-in-gap" else [],
                              "clock": "MPEG-1 Layer III 1152 samples per frame, 44100 Hz; floor milliseconds",
                              "modification": "fixtures.mp3_cases frame selections; reservoir disabled, Xing off. Prefix repeats reference frames, short replacement truncates reference interval.",
                              "labelNote": LABEL_NOTE}
        cases.append(case)

    frames_ref = root / "reference-frames.mp3"
    renamed_ref = root / "speech-reference-frames.mp3"
    frames_ref.rename(renamed_ref)
    for case in native_cases:
        case["reference"] = fixtures.file_ref(renamed_ref, root)
        edits[case["id"]]["source"] = case["reference"]

    independent_path = root / "speech-mp3-independent-encode.mp3"
    fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(ref),
                      "-ar", "44100", "-ac", "1", "-c:a", "libmp3lame", "-b:a", "64k",
                      "-reservoir", "0", "-write_xing", "0", "-id3v2_version", "0", str(independent_path)])
    if media_clock.inspect(independent_path, "mp3") != media_clock.inspect(renamed_ref, "mp3"):
        raise ValueError("independent encode changed the controlled frame clock")
    independent = dict(native_cases[0], id="speech-mp3-independent-encode",
                       local=fixtures.file_ref(independent_path, root),
                       tags=["controlled-splice", "controlled-substitute-sponsor", "independent-encode"])
    cases.append(independent)
    edits[independent["id"]] = {"sourceClip": "reference", "controlledSponsorFrames": [230, 345],
                                "modification": "Independent libmp3lame 64k encode from the same normalized WAV; mono 44100 Hz, reservoir off, Xing off; clock verified equal to 96k reference.",
                                "labelNote": LABEL_NOTE}

    generation = {"python": platform.python_version(), "generatorSha256": fixtures.digest(Path(__file__)),
                  "fixturesHelperSha256": fixtures.digest(Path(fixtures.__file__)),
                  "sourceManifestSha256": fixtures.digest(SOURCE_MANIFEST),
                  "ffmpegVersion": fixtures.command(["ffmpeg", "-version"]).decode().splitlines()[0],
                  "ffprobeVersion": fixtures.command(["ffprobe", "-version"]).decode().splitlines()[0]}
    details = {"schemaVersion": 1, "kind": "controlled-splice", "labelNote": LABEL_NOTE,
               "license": manifest["license"], "licenseUrl": manifest["license_url"],
               "attribution": manifest["attribution"],
               "sourceResource": manifest["source_resource"], "sourceArchive": manifest["source_archive"],
               "sourceManifest": fixtures.file_ref(root / "source-manifest.json", root),
               "notices": [fixtures.file_ref(root / "speech-attribution.md", root)],
               "normalization": {"sampleRate": RATE, "channels": 1, "sampleWidthBytes": 2,
                                 "method": "FFmpeg resampling to signed little-endian PCM; no loudness normalization or silence removal"},
               "sources": [{k: v for k, v in record.items() if k != "samples"} for record in records],
               "clips": {name: spans for name, (_, spans) in clips.items()},
               "referenceSelection": "Lexicographically sorted manifest FLAC filenames, normalized separately, concatenated, first 15000 ms.",
               "referenceControlledSponsor": [6000, 9000], "modifications": edits,
               "frameReference": {"file": fixtures.file_ref(renamed_ref, root), "sourceClip": "reference",
                                  "frameCount": frame_count, "controlledSponsorFrames": [230, 345],
                                  "modification": "Encode libmp3lame 96k mono 44100 Hz, reservoir off, Xing off; includes encoder padding."},
               "generation": generation}
    details_path = root / "speech-provenance.json"
    details_path.write_text(json.dumps(details, indent=2, allow_nan=False) + "\n")
    suite = {"schemaVersion": 1, "episodeKey": hashlib.sha256(b"soundskip-controlled-speech-v1\0" + ref.read_bytes()).hexdigest(),
             "generation": generation,
             "authorization": {"kind": "authorized-derived-speech", "attested": True,
                               "note": "User-supplied authorized local LibriSpeech CC BY 4.0 selection. Local benchmark derivatives. " + LABEL_NOTE,
                               "provenance": fixtures.file_ref(details_path, root)},
             "cases": cases}
    path = root / "suite.json"
    path.write_text(json.dumps(suite, indent=2, allow_nan=False) + "\n")
    return path


def main():
    parser = argparse.ArgumentParser(description="Create controlled speech splices in an empty scratch directory; no downloads")
    parser.add_argument("source", type=Path, help="existing LibriSpeech root, test-clean root, or directory of selected FLAC files")
    parser.add_argument("output", type=Path, help="empty scratch directory outside Git checkouts and source corpus")
    args = parser.parse_args()
    try:
        path = generate(args.source, args.output)
    except (ValueError, OSError, KeyError) as error:
        parser.error(str(error))
    print(path)


if __name__ == "__main__":
    main()
