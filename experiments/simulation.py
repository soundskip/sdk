#!/usr/bin/env python3
"""Seeded nonmusic PCM experiments; matcher adapters never receive truth labels."""

import argparse
import array
from collections import Counter
from dataclasses import dataclass
import importlib
import json
import math
from pathlib import Path
import platform
import random
import queue
import resource
import shlex
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time

import acoustic
import benchmark
import fixtures

RATE = 8000
HOP = 160
FAMILIES = (
    "identical", "variable-fill", "absent", "preroll", "midroll", "postroll",
    "multi-break", "gain", "normalization", "fades", "speed", "drift",
    "reencode", "repeat-transition", "duplicate", "editorial-substitution",
    "editorial-between-anchors", "silence", "unrelated", "corrupt", "incomplete", "long",
)
EASY = {"identical", "variable-fill", "midroll", "multi-break", "gain", "normalization"}
KNOWN_INSIDE = ("identical", "midroll", "gain", "normalization", "fades", "reencode", "long")
NEGATIVE = {"duplicate", "repeat-transition", "silence", "unrelated", "corrupt", "incomplete"}


@dataclass
class Case:
    id: str
    seed: int
    family: str
    reference: array.array
    local: array.array
    marks: list
    truth: dict
    complete: bool = True


def milliseconds(samples):
    return len(samples) * 1000 // RATE


def noise(ms, rng):
    # Reusing random blocks keeps large sweeps feasible without a numeric dependency.
    blocks = [array.array("h", (rng.randrange(-1000, 1001) for _ in range(HOP))) for _ in range(8)]
    output = array.array("h")
    for _ in range(ms // 20):
        gain = rng.randrange(1, 13)
        output.extend(x * gain for x in rng.choice(blocks))
    return output


def complement(spans, duration):
    output, cursor = [], 0
    for a, b in spans:
        if a > cursor:
            output.append([cursor, a])
        cursor = b
    if cursor < duration:
        output.append([cursor, duration])
    return output


def warp(samples, ratio, drift=False):
    size = max(1, round(len(samples) / ratio))
    output = array.array("h")
    for i in range(size):
        t = i / max(1, size - 1)
        position = (t + (ratio - 1) * t * (t - 1) if drift else t) * (len(samples) - 1)
        position = min(len(samples) - 1, max(0, position))
        low = int(position)
        high = min(low + 1, len(samples) - 1)
        output.append(round(samples[low] + (samples[high] - samples[low]) * (position - low)))
    return output


def make_case(index, seed=20260404, long_ms=3600000):
    family = FAMILIES[index % len(FAMILIES)]
    case_seed = seed + index * 104729
    rng = random.Random(case_seed)
    context = rng.randrange(110, 151) * 20
    ad_ms = rng.randrange(20, 81) * 20
    tail = rng.randrange(110, 151) * 20
    if family == "long":
        duration = long_ms if index == FAMILIES.index("long") else min(long_ms, rng.randrange(1500, 4501) * 20)
        context = max(context, duration - ad_ms - tail)
        context -= context % 20
    count = rng.randrange(2, 5) if family == "multi-break" else 1
    reference, local = array.array("h"), array.array("h")
    marks, sponsors, empty = [], [], []
    for n in range(count):
        before = noise(context if n == 0 else tail, rng)
        if family == "preroll":
            before = array.array("h")
        reference.extend(before)
        local.extend(before)
        start = milliseconds(reference)
        ad = noise(ad_ms, rng)
        reference.extend(ad)
        marks.append([start, milliseconds(reference)])
        fill = ad
        if family in {"variable-fill", "multi-break"}:
            fill = noise(rng.randrange(1, 121) * 20, rng)
        if family == "absent":
            fill = array.array("h")
        local_start = milliseconds(local)
        local.extend(fill)
        if fill:
            sponsors.append([local_start, milliseconds(local)])
        else:
            empty.append(local_start)
    after = array.array("h") if family == "postroll" else noise(tail, rng)
    reference.extend(after)
    local.extend(after)
    if family == "gain":
        gain = rng.choice([0.25, 0.5, 1.6, 2.0])
        local = array.array("h", (max(-32768, min(32767, round(x * gain))) for x in local))
    elif family == "normalization":
        gain = 28000 / max(1, max(abs(x) for x in local))
        local = array.array("h", (round(x * gain) for x in local))
    elif family == "fades":
        width = min(len(local) // 2, rng.randrange(20, 81) * HOP)
        for i in range(width):
            local[i] = round(local[i] * i / width)
            local[-1-i] = round(local[-1-i] * i / width)
    elif family in {"speed", "drift"}:
        ratio = rng.choice([0.96, 0.98, 1.02, 1.04])
        old_size = len(local)
        local = warp(local, ratio, family == "drift")
        if family == "speed":
            sponsors = [[round(a * len(local) / old_size), round(b * len(local) / old_size)] for a, b in sponsors]
        else:
            # Invert the monotone source-time curve to keep truth independent of matching.
            def inverse(ms):
                low, high = 0.0, 1.0
                for _ in range(48):
                    t = (low + high) / 2
                    if t + (ratio - 1) * t * (t - 1) < ms * RATE / 1000 / (old_size - 1):
                        low = t
                    else:
                        high = t
                return round((low + high) / 2 * (len(local) - 1) * 1000 / RATE)
            sponsors = [[inverse(a), inverse(b)] for a, b in sponsors]
    elif family == "duplicate":
        offset = milliseconds(local)
        local *= 2
        sponsors += [[a + offset, b + offset] for a, b in sponsors]
    elif family == "repeat-transition":
        # A second full transition must defeat whole-listener uniqueness.
        offset = milliseconds(local)
        local += noise(400, rng) + local
        sponsors += [[a + offset + 400, b + offset + 400] for a, b in sponsors]
    elif family == "editorial-substitution":
        a, b = sponsors[0]
        local[a * 8:b * 8] = noise(b - a, rng)
        sponsors = []
    elif family == "editorial-between-anchors":
        a, b = sponsors[0]
        middle = (a + (b - a) // 40 * 20)
        width = min(200, b - middle)
        local[middle * 8:(middle + width) * 8] = noise(width, rng)
        sponsors = [[a, middle], [middle + width, b]]
        sponsors = [[a, b] for a, b in sponsors if a < b]
    elif family in {"silence", "unrelated"}:
        local = array.array("h", [0]) * len(local) if family == "silence" else noise(milliseconds(local), rng)
        sponsors = []
    elif family == "corrupt":
        local = array.array("h", (rng.randrange(-32768, 32768) for _ in range(len(local))))
        sponsors = []
    elif family == "incomplete":
        local = local[:max(1, len(local) // 2)]
        duration = milliseconds(local)
        sponsors = [[a, min(b, duration)] for a, b in sponsors if a < duration]
    duration = milliseconds(local)
    sponsors = [[a, min(b, duration)] for a, b in sponsors if a < min(b, duration)]
    truth = {"durationMs": duration, "sponsor": sponsors,
             "editorial": complement(sponsors, duration), "emptyBreaks": empty}
    return Case(f"{index:05d}-{family}", case_seed, family, reference, local, marks, truth, family != "incomplete")


def features(samples):
    return [math.log1p(math.sqrt(sum(x * x for x in samples[i:i + HOP]) / HOP))
            for i in range(0, len(samples) - HOP + 1, HOP)]


class Envelope:
    def resolve(self, reference, local, marks, *, complete):
        if not complete:
            return {"status": "abstain", "predicted": [], "reason": "incomplete input"}
        if any(a < 1000 or b + 1000 > milliseconds(reference) for a, b in marks):
            return {"status": "abstain", "predicted": [], "reason": "missing boundary context"}
        ref = features(reference)
        anchors = [acoustic.mark(ref, mark) for mark in marks]
        predicted, status, evidence = acoustic.resolve(features(local), anchors)
        return {"status": status, "predicted": predicted, "evidence": evidence}


class Abstain:
    def resolve(self, reference, local, marks, *, complete):
        return {"status": "abstain", "predicted": [], "reason": "metric control, not a matcher"}


class Worker:
    def __init__(self, command, root):
        self.root = Path(root)
        self.process = subprocess.Popen(shlex.split(command), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        text=True, bufsize=1)
        self.responses = queue.Queue(maxsize=1)
        self.reader = threading.Thread(target=self.read_responses, daemon=True)
        self.reader.start()

    def read_responses(self):
        try:
            while True:
                line = self.process.stdout.readline(1024 * 1024 + 1)
                self.responses.put(line, timeout=120)
                if not line or len(line) > 1024 * 1024:
                    return
        except (ValueError, OSError, queue.Full):
            return

    def resolve(self, reference, local, marks, *, complete):
        for name, samples in (("reference", reference), ("local", local)):
            fixtures.write_wav(self.root / (name + ".wav"), samples)
        request = {"schemaVersion": 1, "reference": str(self.root / "reference.wav"),
                   "local": str(self.root / "local.wav"), "marks": marks,
                   "clock": "decoded-pcm-ms", "complete": complete}
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()
        try:
            line = self.responses.get(timeout=120)
        except queue.Empty as error:
            self.process.kill()
            raise TimeoutError("worker response exceeded 120 seconds") from error
        if not line or len(line) > 1024 * 1024:
            self.process.kill()
            raise ValueError("worker exited or response exceeds 1 MiB")
        return json.loads(line, object_pairs_hook=benchmark.unique_object, parse_constant=benchmark.reject_constant)

    def close(self):
        try:
            self.process.stdin.close()
        except BrokenPipeError:
            pass
        self.process.terminate()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
        self.process.stdout.close()


def reencode(case, root):
    for n, field in enumerate(("reference", "local")):
        source, encoded = [Path(root) / (field + suffix) for suffix in (".wav", ".mp3")]
        fixtures.write_wav(source, getattr(case, field))
        bitrate = ("64k", "96k")[n]
        fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(source),
                          "-ar", "44100", "-c:a", "libmp3lame", "-b:a", bitrate, str(encoded)])
        raw = fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-i", str(encoded),
                                "-ar", str(RATE), "-ac", "1", "-f", "s16le", "-"])
        pcm = array.array("h")
        pcm.frombytes(raw)
        if sys.byteorder != "little":
            pcm.byteswap()
        if len(pcm) != len(getattr(case, field)):
            raise ValueError("codec changed decoded length; timing truth cannot be reused")
        setattr(case, field, pcm)


def validate_result(result, case):
    if not isinstance(result, dict) or result.get("status") not in {"resolved", "abstain", "error"}:
        raise ValueError("backend must return resolved, abstain or error")
    predicted = result.get("predicted")
    benchmark.intervals(predicted, case.truth["durationMs"])
    if result["status"] != "resolved" and predicted:
        raise ValueError("non-resolved result carries candidate intervals")
    if not case.complete and predicted:
        raise ValueError("incomplete listener input carries candidate intervals")
    return {key: result[key] for key in ("status", "predicted", "reason", "evidence") if key in result}


def percentile(values, fraction):
    return sorted(values)[min(len(values) - 1, math.ceil(len(values) * fraction) - 1)] if values else None


def positive_recall(rows):
    correct = sum(row["status"] == "resolved" and row.get("metrics", {}).get("sponsorHitMs", 0) > 0
                  and row["metrics"]["editorialLossMs"] == 0 and row["metrics"]["sponsorMissMs"] == 0
                  for row in rows)
    return {"cases": len(rows), "measured": sum(row["status"] != "not-run" for row in rows),
            "fullyCorrect": correct, "recall": correct / len(rows) if rows else 0}


def summarize(rows, elapsed_ms, peak_rss, thresholds):
    measured = [row for row in rows if row["status"] != "not-run"]
    costs = [row["metrics"] for row in measured if "metrics" in row]
    easy = [row for row in measured if row["family"] in EASY]
    easy_good = sum(row["status"] == "resolved" and row.get("metrics", {}).get("editorialLossMs", 1) == 0
                    and row.get("metrics", {}).get("sponsorMissMs", 1) == 0 for row in easy)
    errors = sum(row["status"] == "error" for row in rows)
    wrong = sum(m["wrongSkips"] for m in costs)
    loss = sum(m["editorialLossMs"] for m in costs)
    negative = sum(bool(row.get("predicted")) for row in measured if row["family"] in NEGATIVE)
    times = [row["resolveMs"] for row in measured]
    boundaries = [abs(e[k]) for m in costs for e in m["boundaryErrors"] for k in ("startErrorMs", "endErrorMs")]
    totals = {"cases": len(rows), "measured": len(measured), "notRun": len(rows) - len(measured),
              "errors": errors, "wrongCandidates": wrong, "negativeCasesWithCandidates": negative,
              "editorialLossMs": loss, "sponsorMissMs": sum(m["sponsorMissMs"] for m in costs),
              "abstentions": sum(row["status"] == "abstain" for row in measured),
              "easyCases": len(easy), "easyFullyCorrect": easy_good,
              "easyRecall": easy_good / len(easy) if easy else 0,
              "boundaryAbsP95Ms": percentile(boundaries, 0.95),
              "resolveP50Ms": statistics.median(times) if times else None,
              "resolveP95Ms": percentile(times, 0.95), "resolveMaxMs": max(times, default=0),
              "longResolveMaxMs": max((row["resolveMs"] for row in measured if row["family"] == "long"), default=0),
              "wallMs": elapsed_ms,
              "processPeakRssBytes": peak_rss}
    checks = {"noErrors": errors == 0, "allCasesRun": totals["notRun"] == 0,
              "familyCoverage": set(FAMILIES).issubset({row["family"] for row in measured}),
              "wrongCandidates": wrong <= thresholds["maxWrongCandidates"],
              "editorialLoss": loss <= thresholds["maxEditorialLossMs"],
              "negativeCandidates": negative == 0, "easyRecall": totals["easyRecall"] >= thresholds["minEasyRecall"],
              "resolveLatency": (totals["resolveP95Ms"] or 0) <= thresholds["maxResolveP95Ms"],
              "longLatency": totals["longResolveMaxMs"] <= thresholds["maxLongResolveMs"],
              "memory": peak_rss <= thresholds["maxRssBytes"]}
    by_family = {}
    for family in FAMILIES:
        group = [row for row in rows if row["family"] == family]
        by_family[family] = {"cases": len(group), "statuses": dict(Counter(row["status"] for row in group)),
                             "wrongCandidates": sum(row.get("metrics", {}).get("wrongSkips", 0) for row in group),
                             "editorialLossMs": sum(row.get("metrics", {}).get("editorialLossMs", 0) for row in group)}
    known_rows = [row for row in rows if row["family"] in KNOWN_INSIDE]
    known = {**positive_recall(known_rows), "minRecall": 0.95,
             "byFamily": {family: positive_recall([row for row in known_rows if row["family"] == family])
                          for family in KNOWN_INSIDE}}
    # Keep broad replacement recall independent of the supported known-inside cohort.
    known_checks = {key: value for key, value in checks.items() if key != "easyRecall"}
    known_checks.update(wrongCandidates=wrong == 0, editorialLoss=loss == 0,
                        positiveRecall=known["recall"] >= known["minRecall"])
    known_checks.update({f"familyRecall:{family}": group["recall"] >= known["minRecall"]
                         for family, group in known["byFamily"].items()})
    known.update(checks=known_checks, passed=all(known_checks.values()))
    return {"totals": totals, "byFamily": by_family, "coverage": dict(sorted(Counter(row["family"] for row in rows).items())),
            "measuredCoverage": dict(sorted(Counter(row["family"] for row in measured).items())),
            "checks": checks, "passed": all(checks.values()), "knownInside": known}


def run(args):
    started = time.perf_counter()
    source_paths = {"generatorSha256": Path(__file__), "metricsSha256": Path(benchmark.__file__),
                    "fixturesSha256": Path(fixtures.__file__), "acousticSha256": Path(acoustic.__file__)}
    source_hashes = {key: fixtures.digest(path) for key, path in source_paths.items()}
    rows = []
    with tempfile.TemporaryDirectory(prefix="soundskip-simulation-") as root:
        if args.worker:
            backend = Worker(args.worker, root)
            executable = shutil.which(shlex.split(args.worker)[0])
            adapter_hash = fixtures.digest(Path(executable)) if executable else None
        elif args.plugin:
            module = importlib.import_module(args.plugin)
            backend = module.make_backend()
            adapter_hash = fixtures.digest(Path(module.__file__)) if getattr(module, "__file__", None) else None
        else:
            backend = Envelope() if args.backend == "envelope" else Abstain()
            adapter_hash = fixtures.digest(Path(acoustic.__file__))
        try:
            for index in range(args.start_index, args.start_index + args.cases):
                family = FAMILIES[index % len(FAMILIES)]
                row = {"id": f"{index:05d}-{family}", "family": family, "seed": args.seed + index * 104729}
                if family == "reencode" and not args.ffmpeg:
                    rows.append(dict(row, status="not-run", reason="enable --ffmpeg for independent encodes"))
                    continue
                begin = time.perf_counter()
                stage = "generationMs"
                try:
                    case = make_case(index, args.seed, args.long_ms)
                    if family == "reencode":
                        reencode(case, root)
                    row["generationMs"] = (time.perf_counter() - begin) * 1000
                    row["inputPcmBytes"] = 2 * (len(case.reference) + len(case.local))
                    row["durationMs"] = case.truth["durationMs"]
                    begin = time.perf_counter()
                    stage = "resolveMs"
                    result = validate_result(backend.resolve(case.reference, case.local, case.marks,
                                                             complete=case.complete), case)
                    row.update(result)
                    row["metrics"] = benchmark.metrics(result["predicted"], case.truth, result["status"])
                except Exception as error:
                    row.update(status="error", predicted=[], reason=f"{type(error).__name__}: {error}")
                row[stage] = (time.perf_counter() - begin) * 1000
                row.setdefault("resolveMs", 0)
                rows.append(row)
        finally:
            if hasattr(backend, "close"):
                backend.close()
    thresholds = {"maxWrongCandidates": 0, "maxEditorialLossMs": 0, "minEasyRecall": args.min_easy_recall,
                  "maxResolveP95Ms": args.max_resolve_ms, "maxLongResolveMs": args.max_long_resolve_ms,
                  "maxRssBytes": args.max_rss_mib * 1024 * 1024}
    summary = summarize(rows, (time.perf_counter() - started) * 1000,
                        benchmark.rss(resource.RUSAGE_SELF) + (benchmark.rss(resource.RUSAGE_CHILDREN) if args.worker else 0), thresholds)
    unchanged = all(fixtures.digest(path) == source_hashes[key] for key, path in source_paths.items())
    for gates in (summary, summary["knownInside"]):
        gates["checks"]["harnessUnchanged"] = unchanged
        gates["passed"] = all(gates["checks"].values())
    return {"schemaVersion": 1, "seed": args.seed, "configuration": {
                "profile": args.profile, "startIndex": args.start_index, "cases": args.cases,
                "longMs": args.long_ms, "ffmpeg": args.ffmpeg}, **source_hashes,
            "backend": args.worker or args.plugin or args.backend, "adapterSha256": adapter_hash,
            "python": platform.python_version(),
            "ffmpeg": fixtures.command(["ffmpeg", "-version"]).decode().splitlines()[0] if args.ffmpeg else None,
            "clock": "decoded-pcm-ms", "thresholds": thresholds, **summary, "rows": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=("smoke", "comprehensive"), default="smoke")
    parser.add_argument("--cases", type=int)
    parser.add_argument("--seed", type=int, default=20260404)
    parser.add_argument("--start-index", type=int, default=0, help="replay a specific case index or shard")
    parser.add_argument("--long-ms", type=int)
    method = parser.add_mutually_exclusive_group()
    method.add_argument("--backend", choices=("envelope", "abstain"), default="envelope")
    method.add_argument("--plugin", help="importable Python module exposing make_backend()")
    method.add_argument("--worker", help="persistent local JSONL command; trusted executable only")
    parser.add_argument("--ffmpeg", action="store_true")
    parser.add_argument("--check-known-inside", action="store_true",
                        help="use known-inside smoke gates for exit status; requires --ffmpeg and --worker; "
                             "broad gates remain reported")
    parser.add_argument("--min-easy-recall", type=float, default=0.95)
    parser.add_argument("--max-resolve-ms", type=float, default=2000)
    parser.add_argument("--max-long-resolve-ms", type=float, default=30000)
    parser.add_argument("--max-rss-mib", type=int, default=512)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.check_known_inside and (args.profile != "smoke" or not args.ffmpeg or not args.worker):
        parser.error("--check-known-inside requires --profile smoke, --ffmpeg and --worker")
    args.cases = args.cases if args.cases is not None else (44 if args.profile == "smoke" else 2200)
    args.long_ms = args.long_ms if args.long_ms is not None else (60000 if args.profile == "smoke" else 3600000)
    if not 1 <= args.cases <= 100000 or not 6000 <= args.long_ms <= 86400000 or args.start_index < 0:
        parser.error("cases must be 1..100000, long-ms 6000..86400000 and start-index nonnegative")
    if (not math.isfinite(args.min_easy_recall) or not 0 <= args.min_easy_recall <= 1 or
            not math.isfinite(args.max_resolve_ms) or args.max_resolve_ms <= 0 or
            not math.isfinite(args.max_long_resolve_ms) or args.max_long_resolve_ms <= 0 or args.max_rss_mib <= 0):
        parser.error("thresholds must be finite and positive; recall must be 0..1")
    report = run(args)
    report["exitGate"] = "knownInside" if args.check_known_inside else "broad"
    report["broadGateResult"] = "PASSED" if report["passed"] else "FAILED"
    report["knownInside"]["gateResult"] = "PASSED" if report["knownInside"]["passed"] else "FAILED"
    args.output.write_text(json.dumps(report, indent=2, allow_nan=False) + "\n")
    print(json.dumps({key: report[key] for key in ("totals", "checks", "passed", "broadGateResult",
                                                 "knownInside", "exitGate")}))
    passed = report["knownInside"]["passed"] if args.check_known_inside else report["passed"]
    raise SystemExit(0 if passed else 1)


if __name__ == "__main__":
    main()
