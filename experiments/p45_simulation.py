#!/usr/bin/env python3
"""Independent nonmusic P4.5 evaluation; sample-clock truth never enters the worker."""

import argparse
import array
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
import math
import os
from pathlib import Path
import platform
import random
import resource
import shutil
import subprocess
import sys
import tempfile
import time

import benchmark
import fixtures
import simulation

RATE = 8000
FAMILIES = (
    "known-original", "known-alternate", "multi-break", "adjacent-complete",
    "adjacent-separate", "gain", "speed-slow", "speed-fast", "drift",
    "intro", "outro", "inside-only", "reencode", "duplicate-listener",
    "alternate-ambiguity", "editorial-island", "small-editorial-island",
    "unseen-fill", "editorial-replacement", "disagreement", "duplicate-votes",
    "single-vote", "absent", "incomplete", "unrelated", "work-limit", "long",
)
CONTROL = {"known-original", "known-alternate", "multi-break", "adjacent-complete", "gain", "reencode"}
NO_STRONG = {"disagreement", "duplicate-votes", "single-vote"}
NO_CANDIDATE = {"duplicate-listener", "alternate-ambiguity", "unseen-fill", "absent", "incomplete", "unrelated"}
PRIOR = {"broadGateResult": "FAILED", "broadEasyResolved": 400, "broadEasyRequested": 600,
         "knownInsideSmokeResolved": 14, "knownInsideSmokeRequested": 14,
         "source": "results-rust.md", "rerunByThisSuite": False}


@dataclass
class Reference:
    samples: array.array
    start: int
    end: int
    source: str
    variant: str


@dataclass
class Case:
    index: int
    seed: int
    family: str
    references: list
    labels: list
    local: array.array
    sponsor: list
    complete: bool = True
    context: str = "both"
    max_work: int = 20_000_000


def noise(count, rng):
    return simulation.noise(math.ceil(count / 160) * 20, rng)[:count]


def pcm_hash(samples):
    value = array.array("h", samples)
    if sys.byteorder != "little":
        value.byteswap()
    return hashlib.sha256(value.tobytes()).hexdigest()


def transform(samples, ratio, drift):
    size = round(len(samples) / ratio)
    result = array.array("h")
    for i in range(size):
        t = i / max(1, size - 1)
        source = (t + drift * t * (t - 1)) * (len(samples) - 1)
        left = max(0, min(len(samples) - 2, int(source)))
        fraction = source - left
        result.append(round(samples[left] * (1 - fraction) + samples[left + 1] * fraction))

    def inverse(position):
        low, high = 0.0, 1.0
        for _ in range(50):
            t = (low + high) / 2
            if (t + drift * t * (t - 1)) * (len(samples) - 1) < position:
                low = t
            else:
                high = t
        return round((low + high) / 2 * (size - 1))
    return result, inverse


def make_case(index, seed=20260405, long_seconds=60):
    family = FAMILIES[index % len(FAMILIES)]
    case_seed = seed + 104729 * index
    rng = random.Random(case_seed)
    before = noise(rng.randrange(130, 161) * 160, rng)
    after = noise(rng.randrange(130, 161) * 160, rng)
    fills = [noise(rng.randrange(160, 221) * 160, rng) for _ in range(2)]
    second = noise(rng.randrange(160, 221) * 160, rng)
    middle = noise(20000, rng)
    if family == "intro":
        before = array.array("h")
    if family == "outro":
        after = array.array("h")
    if family == "inside-only":
        before = after = array.array("h")
    if family == "long":
        # Repeated unrelated editorial padding makes long input cheap without duplicating the marked transition.
        target = max(0, long_seconds * RATE - len(before) - len(fills[0]) - len(after))
        pad = noise(RATE * 5, rng)
        before = (pad * math.ceil(target / len(pad)))[:target] + before
    references = []
    for i, fill in enumerate(fills):
        a, b = len(before), len(before) + len(fill)
        samples = before + fill + after
        if family == "adjacent-complete":
            samples = before + fill + second + after
            b += len(second)
        if family in {"multi-break", "adjacent-separate"}:
            bridge = middle if family == "multi-break" else array.array("h")
            samples = before + fill + bridge + second + after
        references.append([Reference(samples, a, b, "source0", f"fill{i}")])
        if family in {"multi-break", "adjacent-separate"}:
            start = b + (len(middle) if family == "multi-break" else 0)
            references[-1].append(Reference(samples, start, start + len(second), "source0", f"second{i}"))
    # Every alternative and vote exists before the listener rendition is chosen.
    breaks = [[refs[b] for refs in references] for b in range(len(references[0]))]
    labels = [[{"sourceId": "label0", "label": "sponsor"},
               {"sourceId": "label1", "label": "sponsor"}] for _ in breaks]
    if family == "disagreement":
        labels[0].append({"sourceId": "label2", "label": "editorial"})
    if family == "duplicate-votes":
        labels[0] = [{"sourceId": "label0", "label": "sponsor"}] * 3
    if family == "single-vote":
        labels[0] = labels[0][:1]
    choice = 1 if family in {"known-alternate", "multi-break"} else 0
    local = array.array("h", references[choice][0].samples)
    sponsor = [[r.start, r.end] for r in references[choice]]
    case = Case(index, case_seed, family, breaks, labels, local, sponsor)
    if family in {"intro", "outro"}:
        case.context = "at-least-one"
    if family == "inside-only":
        case.context = "inside-only"
    if family == "gain":
        gain = rng.choice([0.3, 0.5, 0.8])
        case.local = array.array("h", (round(v * gain) for v in local))
    elif family in {"speed-slow", "speed-fast", "drift"}:
        ratio = 0.973 if family == "speed-slow" else 1.027 if family == "speed-fast" else 1.0
        case.local, inverse = transform(local, ratio, 0.025 if family == "drift" else 0)
        case.sponsor = [[inverse(a), inverse(b)] for a, b in sponsor]
    elif family == "duplicate-listener":
        case.local = local * 2
        case.sponsor += [[a + len(local), b + len(local)] for a, b in sponsor]
    elif family == "alternate-ambiguity":
        other = references[1][0]
        offset = len(local)
        case.local += other.samples
        case.sponsor += [[other.start + offset, other.end + offset]]
    elif family in {"editorial-island", "small-editorial-island"}:
        a, b = sponsor[0]
        width = 160 if family == "small-editorial-island" else 3200
        start = (a + b) // 2
        case.local[start:start + width] = noise(width, rng)
        case.sponsor = [[a, start], [start + width, b]]
    elif family in {"unseen-fill", "editorial-replacement", "absent"}:
        a, b = sponsor[0]
        fill = noise(b - a + 1600, rng) if family != "absent" else array.array("h")
        case.local[a:b] = fill
        case.sponsor = [[a, a + len(fill)]] if family == "unseen-fill" else []
    elif family == "unrelated":
        case.local = noise(len(local), rng)
        case.sponsor = []
    elif family == "incomplete":
        case.complete = False
    elif family == "work-limit":
        case.max_work = 10
    return case


def codec_roundtrip(samples, root, slot, bitrate):
    source, encoded = root / f"{slot}.wav", root / f"{slot}.mp3"
    fixtures.write_wav(source, samples)
    fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(source),
                      "-ar", "44100", "-c:a", "libmp3lame", "-b:a", bitrate, str(encoded)])
    raw = fixtures.command(["ffmpeg", "-nostdin", "-v", "error", "-i", str(encoded),
                            "-ar", str(RATE), "-ac", "1", "-f", "s16le", "-"])
    result = array.array("h")
    result.frombytes(raw)
    if sys.byteorder != "little":
        result.byteswap()
    if len(result) != len(samples):
        raise ValueError("codec changed decoded length; independent truth cannot be reused")
    return result


def reencode(case, root):
    for b, references in enumerate(case.references):
        for r, reference in enumerate(references):
            reference.samples = codec_roundtrip(reference.samples, root, f"codec-{b}-{r}", "64k")
    case.local = codec_roundtrip(case.local, root, "codec-listener", "96k")


def request_for(case, root):
    breaks = []
    for b, references in enumerate(case.references):
        rows = []
        for r, reference in enumerate(references):
            path = root / f"r-{b}-{r}.wav"
            fixtures.write_wav(path, reference.samples)
            rows.append({"path": str(path), "startSample": reference.start,
                         "endSample": reference.end, "sourceId": reference.source,
                         "variantId": reference.variant})
        breaks.append({"breakId": f"break{b}", "references": rows, "labels": case.labels[b]})
    path = root / "l.wav"
    fixtures.write_wav(path, case.local)
    return {"schemaVersion": 45, "clock": "decoded-pcm-samples", "breaks": breaks,
            "local": str(path), "complete": case.complete,
            "context": case.context, "maxWork": case.max_work}


class Worker(simulation.Worker):
    def resolve_case(self, case):
        request = request_for(case, self.root)
        self.process.stdin.write(json.dumps(request) + "\n")
        self.process.stdin.flush()
        try:
            line = self.responses.get(timeout=120)
        except simulation.queue.Empty as error:
            self.process.kill()
            raise TimeoutError("P4.5 worker response exceeded 120 seconds") from error
        if not line or len(line) > 1024 * 1024:
            self.process.kill()
            raise ValueError("P4.5 worker exited or response exceeded 1 MiB")
        return json.loads(line, object_pairs_hook=benchmark.unique_object, parse_constant=benchmark.reject_constant)


def validate(result, case, engine):
    if not isinstance(result, dict) or result.get("status") not in {"resolved", "abstain", "error"}:
        raise ValueError("invalid worker status")
    predicted = result.get("predicted")
    benchmark.intervals(predicted, len(case.local))
    if (not case.complete or result["status"] != "resolved") and predicted:
        raise ValueError("non-final/non-resolved result carries candidates")
    for name in ("workerWallMs", "workerCpuMs", "workerPeakRssBytes"):
        value = result.get(name)
        if value is not None and (type(value) not in {int, float} or not math.isfinite(value) or value < 0):
            raise ValueError("invalid resource measurement")
    if engine == "alignment":
        work = result.get("work")
        if "work" in result or (case.complete and result["status"] != "error"):
            if type(work) is not int or work < 0:
                raise ValueError("invalid or missing alignment comparison work")
    return result


def alignment_work_within_budget(row):
    if "work" not in row:
        return row["status"] == "error" or not row.get("inputComplete", True)
    work, budget = row["work"], row.get("maxWork")
    return type(work) is int and type(budget) is int and 0 <= work <= budget


def score(case, result, engine):
    predicted = result["predicted"]
    editorial = simulation.complement(case.sponsor, len(case.local))
    hit = sum(benchmark.overlap(p, s) for p in predicted for s in case.sponsor)
    loss = sum(benchmark.overlap(p, e) for p in predicted for e in editorial)
    pairs = benchmark.boundary_pairs(predicted, case.sponsor, len(case.local))
    decisions = result.get("evidence", [])
    raw = [reference["interval"] for decision in decisions for reference in decision.get("references", [])
           if reference.get("interval") is not None] if isinstance(decisions, list) else []
    raw_loss = sum(benchmark.overlap(p, e) for p in raw for e in editorial)
    sponsor_total = sum(b - a for a, b in case.sponsor)
    full_sponsor = bool(hit) and hit == sponsor_total and loss == 0
    all_intervals_covered = bool(case.sponsor) and all(
        sum(benchmark.overlap(p, span) for p in predicted) / (span[1] - span[0]) >= .90
        for span in case.sponsor)
    supported_positive = full_sponsor if engine == "variants" else all_intervals_covered and loss == 0
    return {"rawReferenceCandidateCount": len(raw), "rawReferenceEditorialLossSamples": raw_loss,
            "reviewOnlyDecisions": sum(d.get("level") == "ReviewOnly" for d in decisions) if isinstance(decisions, list) else 0,
            "sponsorHitSamples": hit, "sponsorMissSamples": sum(b - a for a, b in case.sponsor) - hit,
            "editorialLossSamples": loss,
            "wrongCandidates": sum(any(benchmark.overlap(p, e) for e in editorial) for p in predicted),
            "unexpectedCandidate": bool(predicted) and (case.family in NO_CANDIDATE or
                                                       (engine == "variants" and case.family in NO_STRONG) or
                                                       (engine == "alignment" and case.family == "work-limit")),
            "fullSponsor": full_sponsor, "supportedPositive": supported_positive,
            "safePositive": bool(hit) and loss == 0,
            "boundaryErrorsSamples": [[predicted[pi][0] - case.sponsor[ti][0],
                                       predicted[pi][1] - case.sponsor[ti][1]] for ti, pi in pairs],
            "unmatchedTruth": len(case.sponsor) - len(pairs), "unmatchedPredicted": len(predicted) - len(pairs)}


def expected_ineligibility(case, engine):
    if engine == "variants" and any(r.start < 16000 or len(r.samples) - r.end < 16000
                                    for refs in case.references for r in refs):
        return "missing-required-reference-context"
    if engine == "alignment" and (len(case.local) > 600 * RATE or
            any(len(r.samples) > 600 * RATE for refs in case.references for r in refs)):
        return "recording-exceeds-600-second-bound"
    return None


def expected_rejection(row):
    allowed = {
        "missing-required-reference-context": {
            "invalid local acoustic data: invalid mark or insufficient preceding context",
            "invalid local acoustic data: insufficient source context"},
        "recording-exceeds-600-second-bound": {
            "invalid alignment input: invalid reference length or boundaries",
            "invalid alignment input: local audio exceeds 600 seconds"},
    }
    return (row["status"] == "error" and not row.get("predicted") and
            row.get("reason") in allowed.get(row.get("expectedIneligibleReason"), set()))


def summarize(rows, engine, requested, rss_bytes):
    measured = [r for r in rows if r["status"] not in {"error", "not-run"}]
    families = {}
    for family in FAMILIES:
        group = [r for r in rows if r["family"] == family]
        families[family] = {"requested": len(group), "measured": sum(r["status"] not in {"error", "not-run"} for r in group),
                            "statuses": dict(Counter(r["status"] for r in group)),
                            **{key: sum(r.get(key, 0) for r in group) for key in
                               ("sponsorHitSamples", "sponsorMissSamples", "editorialLossSamples", "wrongCandidates")},
                            "safePositives": sum(r.get("safePositive", False) for r in group),
                            "supportedPositives": sum(r.get("supportedPositive", False) for r in group),
                            "fullSponsor": sum(r.get("fullSponsor", False) for r in group),
                            "maxResolveMs": max((r["resolveMs"] for r in group if "resolveMs" in r), default=None),
                            "maxWorkerCpuMs": max((r["workerCpuMs"] for r in group if r.get("workerCpuMs") is not None), default=None),
                            "maxWork": max((r["work"] for r in group if "work" in r), default=None)}
    controls = {f: families[f]["requested"] > 0 and
                   families[f]["supportedPositives"] / families[f]["requested"] >= 0.95 for f in CONTROL}
    wall = [r["resolveMs"] for r in measured]
    cpu = [r["workerCpuMs"] for r in measured if r.get("workerCpuMs") is not None]
    checks = {"allRequestedMeasured": len(measured) == requested,
              "allFamiliesMeasured": all(families[f]["measured"] > 0 for f in FAMILIES),
              "zeroEditorialLoss": not any(r.get("editorialLossSamples", 0) for r in rows),
              "zeroWrongCandidates": not any(r.get("wrongCandidates", 0) or r.get("unexpectedCandidate", False) for r in rows),
              "supportedKnownPositive": all(controls.values()),
              "alignmentWorkWithinBudget": engine != "alignment" or all(
                  alignment_work_within_budget(r) for r in rows if r["status"] != "not-run")}
    accounted = [r for r in rows if (r["status"] in {"resolved", "abstain"} and
                                    not r.get("expectedIneligibleReason")) or expected_rejection(r)]
    ci_checks = {"allRequestedAccounted": len(accounted) == requested,
                 "allFamiliesAccounted": all(families[f]["requested"] > 0 for f in FAMILIES),
                 **{key: checks[key] for key in ("zeroEditorialLoss", "zeroWrongCandidates", "supportedKnownPositive",
                                                "alignmentWorkWithinBudget")}}
    phone = {"p95WallUnder2000ms": bool(wall) and simulation.percentile(wall, .95) <= 2000,
             "p95CpuUnder2000ms": bool(cpu) and simulation.percentile(cpu, .95) <= 2000,
             "workerRssUnder128MiB": rss_bytes is not None and rss_bytes <= 128 * 1024 * 1024}
    return {"engine": engine, "requested": requested, "measured": len(measured), "byFamily": families,
            "checks": checks, "supportedKnownByFamily": controls, "passed": all(checks.values()),
            "ciChecks": ci_checks, "ciPassed": all(ci_checks.values()),
            "errorCount": sum(r["status"] == "error" for r in rows),
            "expectedIneligibleErrors": sum(expected_rejection(r) for r in rows),
            "unexpectedErrors": sum(r["status"] == "error" and not expected_rejection(r) for r in rows),
            "phoneBudgetProxy": {"checks": phone, "passed": all(phone.values()), "actualPhoneMeasurement": False},
            "p50ResolveMs": simulation.percentile(wall, .5), "p95ResolveMs": simulation.percentile(wall, .95),
            "maxResolveMs": max(wall, default=None), "p50WorkerCpuMs": simulation.percentile(cpu, .5),
            "p95WorkerCpuMs": simulation.percentile(cpu, .95), "maxWorkerCpuMs": max(cpu, default=None),
            "maxLogicalPcmBytes": max((r["logicalPcmBytes"] for r in rows if "logicalPcmBytes" in r), default=None),
            "workerPeakRssBytes": rss_bytes,
            "totalEditorialLossMs": sum(r.get("editorialLossSamples", 0) for r in rows) / 8,
            "rawReferenceEditorialLossMs": sum(r.get("rawReferenceEditorialLossSamples", 0) for r in rows) / 8,
            "totalSponsorMissMs": sum(r.get("sponsorMissSamples", 0) for r in rows) / 8}


def source_hashes():
    root = Path(__file__).resolve().parents[1]
    paths = [root / "Cargo.lock", root / "examples/p45_worker.rs", *sorted((root / "src").rglob("*.rs")),
             *[root / "experiments" / name for name in ("p45_simulation.py", "simulation.py", "benchmark.py", "fixtures.py")]]
    return {str(path.relative_to(root)): hashlib.sha256(path.read_bytes()).hexdigest() for path in paths if path.exists()}


def run(args):
    before = source_hashes()
    worker_path = shutil.which(simulation.shlex.split(args.worker)[0]) if args.worker else None
    binary_hash = hashlib.sha256(Path(worker_path).read_bytes()).hexdigest() if worker_path else None
    started = time.perf_counter()
    rows, peak = [], None
    with tempfile.TemporaryDirectory(prefix="p45-", dir=args.scratch) as temporary:
        root = Path(temporary).resolve()
        worker = Worker(args.worker, root) if args.worker else None
        try:
            for index in range(args.start_index, args.start_index + args.cases):
                generation = time.perf_counter()
                family = FAMILIES[index % len(FAMILIES)]
                row = {"index": index, "family": family, "seed": args.seed + index * 104729,
                       "status": "error", "predicted": []}
                case = None
                try:
                    case = make_case(index, args.seed, args.long_seconds if index == FAMILIES.index("long") else min(args.long_seconds, 60))
                    row.update(expectedIneligibleReason=expected_ineligibility(case, args.engine),
                               maxWork=case.max_work, inputComplete=case.complete)
                    if family == "reencode" and not args.ffmpeg:
                        row.update(status="not-run", reason="codec measurement requires --ffmpeg",
                                   **score(case, {"predicted": []}, args.engine))
                        rows.append(row)
                        continue
                    if family == "reencode":
                        reencode(case, root)
                    row.update(localSha256=pcm_hash(case.local),
                               referenceSha256=[[pcm_hash(r.samples) for r in refs] for refs in case.references],
                               truthSponsorSamples=case.sponsor, localSamples=len(case.local),
                               logicalPcmBytes=2 * (len(case.local) + sum(len(r.samples) for refs in case.references for r in refs)),
                               generationMs=(time.perf_counter() - generation) * 1000)
                    resolving = time.perf_counter()
                    if worker:
                        result = worker.resolve_case(case)
                    else:
                        result = {"status": "abstain", "predicted": [], "reason": "metric control"}
                        if args.engine == "alignment":
                            result["work"] = 0
                    result = validate(result, case, args.engine)
                    if worker and result.get("engine") != args.engine:
                        raise ValueError("worker engine differs from requested evaluation engine")
                    row.update(result, resolveMs=(time.perf_counter() - resolving) * 1000,
                               maxWork=case.max_work, inputComplete=case.complete)
                    row.update(score(case, result, args.engine))
                    if result.get("workerPeakRssBytes") is not None:
                        peak = max(peak or 0, result["workerPeakRssBytes"])
                except Exception as error:
                    row.update(status="error", predicted=[], reason=str(error).replace(str(root), "<scratch>"))
                    if case is not None:
                        row.update(score(case, {"predicted": []}, args.engine))
                row.setdefault("generationMs", (time.perf_counter() - generation) * 1000)
                row["expectedRejection"] = expected_rejection(row)
                rows.append(row)
        finally:
            if worker:
                worker.close()
    summary = summarize(rows, args.engine, args.cases, peak)
    unchanged = before == source_hashes()
    if worker_path:
        unchanged &= binary_hash == hashlib.sha256(Path(worker_path).read_bytes()).hexdigest()
    summary["checks"]["unchangedSourcesAndWorker"] = unchanged
    summary["passed"] = all(summary["checks"].values())
    summary["ciChecks"]["unchangedSourcesAndWorker"] = unchanged
    summary["ciPassed"] = all(summary["ciChecks"].values())
    return {"schemaVersion": 45, "simulationOnly": True, "priorOutcomesUntouched": PRIOR,
            "seed": args.seed, "startIndex": args.start_index, "cases": args.cases, "longSeconds": args.long_seconds,
            "worker": args.worker or "abstain-control", "workerSha256": binary_hash,
            "sourceSha256": before, "python": platform.python_version(), "platform": platform.system(),
            "architecture": platform.machine(), "logicalCpus": os.cpu_count(),
            "cpuModel": platform.processor() or None,
            "ffmpegVersion": subprocess.check_output(["ffmpeg", "-version"], text=True).splitlines()[0] if args.ffmpeg else None,
            "command": sys.argv, "wallMs": (time.perf_counter() - started) * 1000,
            "parentPeakRssBytes": benchmark.rss(resource.RUSAGE_SELF),
            "summary": summary, "rows": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", choices=("variants", "alignment"), required=True)
    parser.add_argument("--worker", help="trusted JSONL worker command, configured with the same engine")
    parser.add_argument("--profile", choices=("smoke", "comprehensive"), default="smoke")
    parser.add_argument("--seed", type=int, default=20260405)
    parser.add_argument("--cases", type=int)
    parser.add_argument("--start-index", type=int, default=0)
    parser.add_argument("--long-seconds", type=int)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--ffmpeg", action="store_true")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--gate", choices=("report", "safety", "smoke", "ci", "full", "phone"), default="full")
    args = parser.parse_args()
    args.cases = args.cases if args.cases is not None else len(FAMILIES) * (1 if args.profile == "smoke" else 20)
    args.long_seconds = args.long_seconds if args.long_seconds is not None else (60 if args.profile == "smoke" else 3600)
    if not 1 <= args.cases <= 100000 or args.start_index < 0 or not 15 <= args.long_seconds <= 86400:
        parser.error("cases 1..100000, start-index >=0, long-seconds 15..86400 required")
    args.scratch.mkdir(parents=True, exist_ok=True)
    report = run(args)
    summary = report["summary"]
    safety = all(summary["checks"][key] for key in ("zeroEditorialLoss", "zeroWrongCandidates", "allRequestedMeasured",
                                                  "alignmentWorkWithinBudget", "unchangedSourcesAndWorker"))
    passed = args.gate == "report" or (safety if args.gate in {"safety", "smoke"} else summary["passed"])
    if args.gate == "smoke":
        controls = [v for f, v in summary["byFamily"].items() if f in CONTROL and v["requested"]]
        passed &= bool(controls) and all(v["supportedPositives"] / v["requested"] >= .95 for v in controls)
    if args.gate == "ci":
        passed = summary["ciPassed"]
    if args.gate == "phone":
        passed &= summary["phoneBudgetProxy"]["passed"]
    report.update(exitGate=args.gate, exitGatePassed=passed,
                  fullGateResult="PASSED" if summary["passed"] else "FAILED")
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"summary": summary, "priorOutcomesUntouched": PRIOR,
                      "exitGate": args.gate, "exitGatePassed": passed, "fullGateResult": report["fullGateResult"]}))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
