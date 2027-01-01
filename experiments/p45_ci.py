#!/usr/bin/env python3
"""Run all P4.5 smoke families and repeated small-island safety probes without fail-fast."""

import argparse
import hashlib
import json
from pathlib import Path
import shlex
import subprocess
import sys


RUNNER = Path(__file__).with_name("p45_simulation.py")


def plan(engines, island_seeds):
    for engine in engines:
        yield engine, "all-families", None, "ci"
        for k in range(island_seeds):
            yield engine, f"island-{k:02d}", 16 + 27 * k, "safety"


def run(worker, output, scratch, engines, island_seeds, seed):
    driver_hash = hashlib.sha256(Path(__file__).read_bytes()).hexdigest()
    output.mkdir(parents=True, exist_ok=True)
    scratch.mkdir(parents=True, exist_ok=True)
    runs, unique, inconsistent = [], {}, []
    for engine, name, index, gate in plan(engines, island_seeds):
        path = output / f"{engine}-{name}.json"
        path.unlink(missing_ok=True)
        command = [sys.executable, str(RUNNER), "--engine", engine,
                   "--worker", shlex.join([str(worker), "--engine", engine]),
                   "--gate", gate, "--seed", str(seed), "--scratch", str(scratch), "--output", str(path)]
        if index is None:
            command.append("--ffmpeg")
        else:
            command += ["--start-index", str(index), "--cases", "1"]
        item = {"engine": engine, "cohort": name, "report": path.name, "command": command, "passed": False}
        try:
            result = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, timeout=600)
            item["exitCode"] = result.returncode
            if not path.is_file():
                raise ValueError("runner produced no report")
            report = json.loads(path.read_text())
            item.update(passed=result.returncode == 0 and report["exitGatePassed"],
                        exitGate=report["exitGate"], fullGateResult=report["fullGateResult"],
                        metrics=report["summary"], workerSha256=report["workerSha256"],
                        sourceSha256=report["sourceSha256"])
            for row in report["rows"]:
                key = (engine, row["index"])
                previous = unique.get(key)
                if previous and (previous["status"], previous.get("predicted")) != (row["status"], row.get("predicted")):
                    inconsistent.append({"engine": engine, "index": row["index"]})
                unique.setdefault(key, row)
        except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
            item["error"] = type(error).__name__
        runs.append(item)
        print(f"{engine} {name}: {'PASSED' if item['passed'] else 'FAILED'}", flush=True)
    totals = {}
    for engine in engines:
        rows = [row for (which, _), row in unique.items() if which == engine]
        totals[engine] = {
            "uniqueRequestedCases": 27 + island_seeds - (1 if island_seeds else 0),
            "uniqueRecordedCases": len(rows),
            "editorialLossSamples": sum(row.get("editorialLossSamples", 0) for row in rows),
            "wrongCandidates": sum(row.get("wrongCandidates", 0) for row in rows),
            "sponsorMissSamples": sum(row.get("sponsorMissSamples", 0) for row in rows),
            "errors": sum(row["status"] == "error" for row in rows),
            "expectedIneligibleErrors": sum(row.get("expectedRejection", False) for row in rows),
            "islandIndices": [16 + 27 * k for k in range(island_seeds)],
        }
    provenance = [(item.get("workerSha256"), item.get("sourceSha256")) for item in runs]
    stable = (bool(provenance) and all(value == provenance[0] for value in provenance) and
              driver_hash == hashlib.sha256(Path(__file__).read_bytes()).hexdigest())
    summary = {"simulationOnly": True, "seed": seed, "islandSeeds": island_seeds,
               "passed": bool(runs) and all(item["passed"] for item in runs) and not inconsistent and stable,
               "sameSourcesAndWorkerAcrossRuns": stable, "driverSha256": driver_hash,
               "inconsistentRepeatedCases": inconsistent, "uniqueCaseTotals": totals, "runs": runs,
               "unsupportedPolicy": "Documented API rejections remain error rows; full-gate and all metrics retained in each report.",
               "priorBroadTarget": "FAILED 400/600; not rerun or replaced"}
    (output / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True, help="trusted built p45_worker executable")
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument("--scratch", type=Path, required=True)
    parser.add_argument("--engine", choices=("both", "variants", "alignment"), default="both")
    parser.add_argument("--island-seeds", type=int, default=20)
    parser.add_argument("--seed", type=int, default=20260405)
    args = parser.parse_args()
    if not 1 <= args.island_seeds <= 1000:
        parser.error("island-seeds must be 1..1000")
    if not args.worker.is_file():
        parser.error("worker executable must exist")
    engines = ("variants", "alignment") if args.engine == "both" else (args.engine,)
    summary = run(args.worker.resolve(), args.output_dir.resolve(), args.scratch.resolve(), engines,
                  args.island_seeds, args.seed)
    return 0 if summary["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
