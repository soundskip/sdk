#!/usr/bin/env python3
"""Offline paired-file evaluation; labels never enter the matcher."""

import argparse
import hashlib
import json
from pathlib import Path
import platform
import resource
import subprocess
import sys
import tempfile
import time

import acoustic
import fixtures
import media_clock

MAX_FILE = 512 * 1024 * 1024


def integer(value):
    return type(value) is int


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON field")
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError("non-finite JSON number")


def intervals(value, duration):
    if not isinstance(value, list) or len(value) > 1024:
        raise ValueError("intervals must be arrays of at most 1024 entries")
    previous = 0
    for span in value:
        if (not isinstance(span, list) or len(span) != 2 or
                not all(integer(n) for n in span) or
                not 0 <= previous <= span[0] < span[1] <= duration):
            raise ValueError("intervals must be ordered, disjoint integer milliseconds")
        previous = span[1]
    return value


def local_file(root, item):
    name, expected = item["path"], item["sha256"]
    if not isinstance(name, str) or "://" in name or Path(name).is_absolute():
        raise ValueError("suite files must be relative local paths")
    path = (root / name).resolve()
    if not path.is_relative_to(root.resolve()) or not path.is_file() or path.stat().st_size > MAX_FILE:
        raise ValueError("file must be regular, contained in suite directory, at most 512 MiB")
    if (not isinstance(expected, str) or len(expected) != 64 or
            any(c not in "0123456789abcdef" for c in expected)):
        raise ValueError("file sha256 must be lowercase hex")
    with path.open("rb") as source:
        digest = hashlib.file_digest(source, "sha256").hexdigest()
    if digest != expected:
        raise ValueError("file hash does not match authorized suite")
    return path


def load_suite(path):
    path = Path(path).resolve()
    if path.stat().st_size > 8 * 1024 * 1024:
        raise ValueError("suite exceeds 8 MiB")
    suite = json.loads(path.read_text(), object_pairs_hook=unique_object, parse_constant=reject_constant)
    auth = suite.get("authorization", {})
    provenance_kinds = {"generated-nonmusic": "synthetic-design", "authorized-local": "human-manual",
                        "authorized-derived-speech": "controlled-splice"}
    if type(suite.get("schemaVersion")) is not int or suite["schemaVersion"] != 1 or auth.get("attested") is not True or auth.get("kind") not in provenance_kinds:
        raise ValueError("explicit authorized-local, authorized-derived-speech or generated-nonmusic attestation required")
    key = suite["episodeKey"]
    if not isinstance(key, str) or len(key) != 64 or any(c not in "0123456789abcdef" for c in key):
        raise ValueError("episode key must be 64 lowercase hex characters")
    if not isinstance(suite["cases"], list) or not 1 <= len(suite["cases"]) <= 1024:
        raise ValueError("suite needs 1..1024 cases")
    ids, clocks = set(), {}
    for case in suite["cases"]:
        if not isinstance(case["id"], str) or not case["id"] or case["id"] in ids:
            raise ValueError("unique nonempty case IDs required")
        ids.add(case["id"])
        provenance = case["provenance"]
        allowed = provenance_kinds[auth["kind"]]
        if provenance.get("kind") != allowed or not provenance.get("labeler") or not provenance.get("method"):
            raise ValueError("human-manual labels required for authorized local recordings; provider assertions are not truth")
        if (case["format"], case["clock"]) not in (("wav", "decoded-pcm-ms"), ("mp3", "mp3-encoded-frame-ms")):
            raise ValueError("unsupported format or time clock")
        truth = case["truth"]
        duration = truth["durationMs"]
        if not integer(duration) or not 0 < duration <= 86400000:
            raise ValueError("truth duration must be 1..86400000 ms")
        spans = sorted(intervals(truth["sponsor"], duration) + intervals(truth["editorial"], duration))
        cursor = 0
        for a, b in spans:
            if a != cursor:
                raise ValueError("truth must partition all local audio into sponsor and editorial")
            cursor = b
        if cursor != duration:
            raise ValueError("truth partition does not cover duration")
        empty = truth["emptyBreaks"]
        if not isinstance(empty, list) or any(not integer(x) or not 0 <= x <= duration for x in empty):
            raise ValueError("empty breaks must be millisecond points within duration")
        marks = case["marks"]
        if not isinstance(marks, list) or not 1 <= len(marks) <= 1024:
            raise ValueError("case needs 1..1024 reference marks")
        fields = ("startMs", "endMs") if case["format"] == "wav" else ("startFrame", "endFrame")
        previous = 0
        for mark in marks:
            if set(mark) != set(fields) or not all(integer(mark[f]) for f in fields):
                raise ValueError("reference marks must use their declared clock")
            start, end = (mark[f] for f in fields)
            if not 0 < start < end or start < previous:
                raise ValueError("reference marks must be positive, ordered and nonoverlapping")
            previous = end
        media = {}
        for field in ("reference", "local"):
            file_path = local_file(path.parent, case[field])
            cache_key = (case[field]["sha256"], case["format"])
            if cache_key not in clocks:
                clocks[cache_key] = media_clock.inspect(file_path, case["format"])
            media[field] = clocks[cache_key]
        if duration != media["local"]["durationMs"]:
            raise ValueError("truth duration does not match local media clock")
        reference = media["reference"]
        for mark in marks:
            if case["format"] == "wav":
                if mark["startMs"] < 1000 or mark["endMs"] + 1000 > reference["durationMs"]:
                    raise ValueError("reference mark lacks one-second WAV context")
            elif mark["startFrame"] < 8 or mark["endFrame"] + 8 > reference["frameCount"]:
                raise ValueError("reference mark lacks eight-frame MP3 context")
    return suite


def overlap(a, b):
    return max(0, min(a[1], b[1]) - max(a[0], b[0]))


def boundary_pairs(predicted, truth, duration):
    width = len(predicted) + 1
    directions = bytearray((len(truth) + 1) * width)
    previous = [0] * width
    for ti, target in enumerate(truth, 1):
        current = [0] * width
        for pi, prediction in enumerate(predicted, 1):
            best, direction = previous[pi], 0
            if current[pi - 1] > best:
                best, direction = current[pi - 1], 1
            shared = overlap(target, prediction)
            if shared:
                # Cardinality outranks overlap; disjoint interval overlap totals cannot exceed duration.
                candidate = previous[pi - 1] + duration + 1 + shared
                if candidate > best:
                    best, direction = candidate, 2
            current[pi] = best
            directions[ti * width + pi] = direction
        previous = current
    pairs = []
    ti, pi = len(truth), len(predicted)
    while ti and pi:
        direction = directions[ti * width + pi]
        if direction == 2:
            pairs.append((ti - 1, pi - 1))
            ti, pi = ti - 1, pi - 1
        elif direction == 1:
            pi -= 1
        else:
            ti -= 1
    return list(reversed(pairs))


def metrics(predicted, truth, status):
    duration = truth["durationMs"]
    intervals(predicted, duration)
    sponsors, editorial = truth["sponsor"], truth["editorial"]
    loss = sum(overlap(p, e) for p in predicted for e in editorial)
    hit = sum(overlap(p, s) for p in predicted for s in sponsors)
    errors = []
    for ti, pi in boundary_pairs(predicted, sponsors, duration):
        span, best = sponsors[ti], predicted[pi]
        errors.append({"truthIndex": ti, "predictionIndex": pi,
                       "startErrorMs": best[0] - span[0], "endErrorMs": best[1] - span[1]})
    return {"abstained": status == "abstain", "wrongSkips": sum(any(overlap(p, e) for e in editorial) for p in predicted),
            "editorialLossMs": loss, "sponsorHitMs": hit,
            "sponsorMissMs": sum(b - a for a, b in sponsors) - hit,
            "boundaryErrors": errors, "unmatchedTruthIntervals": len(sponsors) - len(errors),
            "unmatchedPredictedIntervals": len(predicted) - len(errors),
            "emptyBreakCount": len(truth["emptyBreaks"]),
            "emptyBreakWrongSkips": sum(any(p[0] <= point < p[1] for p in predicted) for point in truth["emptyBreaks"])}


def rss(who):
    value = resource.getrusage(who).ru_maxrss
    return int(value if sys.platform == "darwin" else value * 1024)


def run_cli(args):
    started = time.perf_counter()
    result = subprocess.run(args, capture_output=True, timeout=120)
    elapsed = (time.perf_counter() - started) * 1000
    return result, elapsed


def native(case, root, key, cli):
    documents, mark_ms = [], 0
    for mark in case["marks"]:
        flags = ["--start-ms", str(mark["startMs"]), "--end-ms", str(mark["endMs"])] if case["format"] == "wav" else ["--start-frame", str(mark["startFrame"]), "--end-frame", str(mark["endFrame"])]
        result, elapsed = run_cli([cli, "mark", str(root / case["reference"]["path"]), "--episode", key, "--version", "1", *flags])
        mark_ms += elapsed
        if result.returncode:
            return {"status": "error", "predicted": [], "reason": "native reference marking rejected", "markMs": mark_ms}
        documents.append(json.loads(result.stdout))
    document = documents[0]
    document["segments"] = [segment for doc in documents for segment in doc["segments"]]
    data = json.dumps(document).encode()
    with tempfile.TemporaryDirectory(prefix="soundskip-mark-") as temporary:
        annotations = Path(temporary) / "annotations.json"
        annotations.write_bytes(data)
        result, resolve_ms = run_cli([cli, "resolve", str(root / case["local"]["path"]),
                                      "--episode", key, "--annotations", str(annotations)])
    if result.returncode:
        diagnostic = result.stderr.decode("utf-8", errors="replace")
        expected_rejection = result.returncode == 1 and diagnostic.startswith(("soundskip: segment ", "soundskip: resolved segments overlap"))
        predicted = []
        status = "abstain" if expected_rejection else "error"
        reason = "native missing, ambiguous or unordered anchors" if expected_rejection else "unexpected native failure"
    else:
        output = json.loads(result.stdout)
        predicted = [[s["startMs"], s["endMs"]] for s in output["segments"]]
        status, reason = "resolved", None
    return {"status": status, "reason": reason, "predicted": predicted,
            "markMs": mark_ms, "resolveMs": resolve_ms,
            "anchorDigestBytes": 64 * len(document["segments"]), "annotationBytes": len(data),
            "fingerprintTiming": "mark includes parsing, hashing, uniqueness check and CLI startup; resolve includes local indexing and CLI startup",
            "nativeExitCode": result.returncode,
            "nativeChildPeakRssBytes": rss(resource.RUSAGE_CHILDREN)}


def acoustic_result(case, root):
    if case["format"] != "wav":
        return {"status": "unsupported", "predicted": [], "reason": "acoustic prototype accepts normalized WAV only"}
    started = time.perf_counter()
    reference = acoustic.fingerprint(root / case["reference"]["path"])
    reference_ms = (time.perf_counter() - started) * 1000
    started = time.perf_counter()
    local = acoustic.fingerprint(root / case["local"]["path"])
    local_ms = (time.perf_counter() - started) * 1000
    started = time.perf_counter()
    anchors = [acoustic.mark(reference, [m["startMs"], m["endMs"]]) for m in case["marks"]]
    mark_ms = (time.perf_counter() - started) * 1000
    started = time.perf_counter()
    predicted, status, evidence = acoustic.resolve(local, anchors)
    resolve_ms = (time.perf_counter() - started) * 1000
    return {"status": status, "predicted": predicted, "evidence": evidence,
            "referenceFingerprintMs": reference_ms, "localFingerprintMs": local_ms,
            "fingerprintScalarCount": len(reference) + len(local),
            "fingerprintLogicalFloat64Bytes": (len(reference) + len(local)) * 8,
            "anchorScalarCount": len(anchors) * 2 * acoustic.WINDOW,
            "markMs": mark_ms, "resolveMs": resolve_ms}


def worker(payload):
    started = time.perf_counter()
    case, root = payload["case"], Path(payload["root"])
    # Workers receive no target labels, so matching cannot consult truth.
    result = native(case, root, payload["key"], payload["cli"]) if payload["backend"] == "native" else acoustic_result(case, root)
    result.update(workerWallMs=(time.perf_counter() - started) * 1000,
                  workerPeakRssBytes=rss(resource.RUSAGE_SELF))
    return result


def evaluate(suite_path, backend, cli=None, repeats=1):
    suite_path = Path(suite_path).resolve()
    suite = load_suite(suite_path)
    binary_hash = fixtures.digest(Path(cli)) if cli else None
    rows = []
    for case in suite["cases"]:
        matcher_case = {k: case[k] for k in ("format", "reference", "local", "marks")}
        for repeat in range(repeats):
            payload = {"case": matcher_case, "root": str(suite_path.parent), "key": suite["episodeKey"], "backend": backend, "cli": cli}
            started = time.perf_counter()
            process = subprocess.run([sys.executable, str(Path(__file__).resolve()), "--worker"],
                                     input=json.dumps(payload), capture_output=True, text=True, timeout=300)
            if process.returncode:
                raise RuntimeError("benchmark worker failed: " + process.stderr[-2000:])
            result = json.loads(process.stdout)
            result.update(id=case["id"], repeat=repeat, backend=backend, clock=case["clock"], provenance=case["provenance"],
                          referenceBytes=(suite_path.parent / case["reference"]["path"]).stat().st_size,
                          localBytes=(suite_path.parent / case["local"]["path"]).stat().st_size,
                          referenceSha256=case["reference"]["sha256"], localSha256=case["local"]["sha256"],
                          isolatedWallMs=(time.perf_counter() - started) * 1000)
            result["metrics"] = None if result["status"] in ("unsupported", "error") else metrics(result["predicted"], case["truth"], result["status"])
            rows.append(result)
    if cli and fixtures.digest(Path(cli)) != binary_hash:
        raise ValueError("native binary changed during benchmark")
    return {"schemaVersion": 1, "suiteSha256": fixtures.digest(suite_path),
            "generation": suite.get("generation"),
            "environment": {"python": platform.python_version(), "platform": platform.platform(),
              "benchmarkSha256": fixtures.digest(Path(__file__)),
              "acousticSha256": fixtures.digest(Path(acoustic.__file__)),
              "nativeBinarySha256": binary_hash,
              "acousticConfig": {"hopMs": acoustic.HOP_MS, "windowHops": acoustic.WINDOW,
                                 "minimumCorrelation": acoustic.MIN_CORRELATION, "minimumMargin": acoustic.MIN_MARGIN}},
            "authorization": suite["authorization"], "rows": rows,
            "totals": {"evaluated": sum(r["metrics"] is not None for r in rows),
                       "unsupported": sum(r["status"] == "unsupported" for r in rows),
                       "errors": sum(r["status"] == "error" for r in rows),
                       "abstentions": sum(r["status"] == "abstain" for r in rows),
                       "wrongSkips": sum(r["metrics"]["wrongSkips"] for r in rows if r["metrics"]),
                       "editorialLossMs": sum(r["metrics"]["editorialLossMs"] for r in rows if r["metrics"])}}


def main():
    parser = argparse.ArgumentParser(description="Benchmark authorized local paired files without network access")
    commands = parser.add_subparsers(dest="command", required=True)
    generate = commands.add_parser("generate", help="create nonmusic noise fixtures in scratch")
    generate.add_argument("directory", type=Path)
    generate.add_argument("--without-ffmpeg", action="store_true")
    run = commands.add_parser("run", help="evaluate a local truth suite")
    run.add_argument("suite", type=Path)
    run.add_argument("--backend", choices=("native", "acoustic"), required=True)
    run.add_argument("--cli", type=Path)
    run.add_argument("--repeats", type=int, default=1)
    run.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.command == "generate":
        if args.directory.exists() and any(args.directory.iterdir()):
            parser.error("fixture directory must be empty")
        print(fixtures.generate(args.directory, not args.without_ffmpeg))
    else:
        if args.backend == "native" and (args.cli is None or not args.cli.is_file()):
            parser.error("native backend requires --cli pointing to a built executable")
        if not 1 <= args.repeats <= 100:
            parser.error("repeats must be 1..100")
        cli = str(args.cli.resolve()) if args.cli else None
        report = evaluate(args.suite, args.backend, cli, args.repeats)
        args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
        print(json.dumps(report["totals"]))


if __name__ == "__main__":
    if sys.argv[1:] == ["--worker"]:
        print(json.dumps(worker(json.load(sys.stdin)), allow_nan=False))
    else:
        main()
