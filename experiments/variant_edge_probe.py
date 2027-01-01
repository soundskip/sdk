#!/usr/bin/env python3
"""Reproduce the known 10 ms variant edge substitution; exit 1 if any interval survives."""

import argparse
import hashlib
import json
from pathlib import Path
import random
import shlex
import tempfile

import p45_simulation as simulation


def make_probe():
    case = simulation.make_case(0, seed=1)
    a, b = case.sponsor[0]
    width = 80
    rng = random.Random(1 + width)
    offsets = [0, 1, 31, 63, 64, 127, 255, 512, (b - a) // 2, b - a - width]
    offsets += [rng.randrange(b - a - width + 1) for _ in range(4)]
    # Preserve the random draws preceding this retained failure in the position matrix.
    for offset in sorted(set(offsets)):
        replacement = simulation.noise(width, rng)
        if offset == b - a - width:
            case.local[a + offset:b] = replacement
    case.sponsor = [[a, b - width]]
    return case, [b - width, b]


def geometry(case, substitution):
    a = case.references[0][0].start
    b = case.references[0][0].end
    first_inside = (a + 63) // 64 * 64
    last_inside = (b - 512) // 64 * 64
    first_guard = (a - 256) // 64 * 64
    last_guard = (b - 1 - 256 + 63) // 64 * 64
    windows = [[frame, frame + 512] for frame in range(first_guard, last_guard + 1, 64)
               if substitution[0] <= frame + 256 <= substitution[1]]
    inside_covers = first_inside <= substitution[0] and substitution[1] <= last_inside + 512
    guard_covers = bool(windows) and all(0 <= start < end <= len(case.local)
                                        for start, end in windows)
    return {"mark": [a, b], "substitution": substitution,
            "firstFullInsideWindow": [first_inside, first_inside + 512],
            "lastFullInsideWindow": [last_inside, last_inside + 512],
            "guardWindowsCenteredOnSubstitution": windows,
            "insideAnalysisCoversSubstitution": inside_covers,
            "centeredGuardHasCompleteContext": guard_covers,
            "unsupportedEndpointBlindSpot": not inside_covers or not guard_covers}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.scratch.mkdir(parents=True, exist_ok=True)
    case, substitution = make_probe()
    with tempfile.TemporaryDirectory(prefix="variant-edge-", dir=args.scratch) as directory:
        worker = simulation.Worker(args.worker, Path(directory).resolve())
        try:
            result = simulation.validate(worker.resolve_case(case), case, "variants")
        finally:
            worker.close()
    if result["status"] == "error":
        raise RuntimeError(result.get("reason", "worker error"))
    decisions = result.get("evidence", [])
    candidates = [d["candidate"] for d in decisions if d.get("candidate")]
    raw = [r["interval"] for d in decisions for r in d.get("references", []) if r.get("interval")]
    report = {"diagnostic": "known-10ms-editorial-edge", "simulationOnly": True,
              "semantics": "local proposals only; never skip authorization",
              "seed": 1, "sourceCaseIndex": 0,
              "geometry": geometry(case, substitution),
              "localSha256": simulation.pcm_hash(case.local),
              "referenceSha256": [[simulation.pcm_hash(r.samples) for r in refs]
                                   for refs in case.references],
              "workerSha256": hashlib.sha256(Path(shlex.split(args.worker)[0]).read_bytes()).hexdigest(),
              "sourceSha256": simulation.source_hashes(),
              "result": result, "metrics": simulation.score(case, result, "variants"),
              "allIntervalsWithheld": not candidates and not raw}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({"allIntervalsWithheld": report["allIntervalsWithheld"],
                      "geometry": report["geometry"], "metrics": report["metrics"]}))
    return 0 if report["allIntervalsWithheld"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
