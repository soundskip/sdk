# Independent P4.5 simulation

`p45_simulation.py` evaluates complete known fills, labeled alternatives and
explicit approximate alignment through a separate Rust worker. It keeps
`simulation.py`, its tests, its worker and all prior results unchanged. The prior
broad replacement target remains **FAILED: 400/600** easy cases. Its separate
known-inside smoke result remains 14/14. This suite does not rerun or replace
those outcomes.

Everything is seeded nonmusical noise. No podcast corpus, network service,
provider adapter, listener history or real recording is needed. Results describe
constructed cases, not real-world accuracy. Neither engine authorizes skipping.

## Run

Use Rust stable, Python 3.11+ and local FFmpeg with `libmp3lame`. Run from the SDK
checkout containing both `variants` and `alignment` modules:

```sh
cargo build --offline --locked --release --example p45_worker
cargo test --offline --locked --example p45_worker
SOUNDSKIP_P45_WORKER="$PWD/target/release/examples/p45_worker" \
  SOUNDSKIP_P45_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_p45_simulation.py'
mkdir -p target/p45-scratch
python3 experiments/p45_ci.py \
  --worker target/release/examples/p45_worker \
  --scratch target/p45-scratch --output-dir target/p45-ci
```

The CI driver runs both engines through all 27 families and repeats the 20 ms
editorial-island family across 20 independent case seeds per engine (indices
`16 + 27*k`, including 43 and 97). It runs every probe even after failure, retains
all 42 full reports and writes `summary.json` with each selected/full gate,
resource measurements, errors, source digests and deduplicated case totals.
Use a fresh output directory to retain prior runs. Repeated index 16 is counted
once in unique-case totals; differing repeated predictions fail the driver.
`--engine` scopes a run and `--island-seeds` makes sweep size explicit.

The per-engine CI gate scores all 27 families, including the 20 ms editorial island. It
requires all requests accounted, every family represented, zero wrong candidates,
zero editorial loss, unchanged sources/worker and at least 95% supported-positive
recall independently per known control family. Variants require full sponsor
coverage; alignment requires at least 90% coverage of every truth sponsor
interval, with zero editorial loss. An always-abstaining control fails. This
constructed gate does not claim that the older broad replacement target passes.
It is RED on the measured baseline; see [results-p45.md](results-p45.md).

Documented unsupported reference-context/duration operations remain visible error
rows. Eligibility is determined before matching from the input and public API
limits. Only the exact documented error and zero candidates can count as an
expected rejection in CI. Error and measured counts are never relabeled. Unknown
errors, codec generation failures, missing measurements and safety losses still
fail; the strict full gate also remains unchanged. Do not infer new unsupported
categories from a failing result.

The driver's island sweeps use `--cases 1 --gate safety` and separate reports.
These negatives may abstain but may not cover editorial samples; the main gate's
known-positive controls prevent an always-abstaining engine from passing the
combined check. The known alignment failures at 43 and 97 occur outside the
first 27 cases and are always included in the default sweep. The older
six-case `--gate smoke` subset omits editorial islands and is insufficient as
a safety CI job.

The full smoke profile requests one case from every family, including codec and
60-second long input. Run each engine explicitly; there is no fallback:

```sh
python3 experiments/p45_simulation.py --engine variants --ffmpeg \
  --worker './target/release/examples/p45_worker --engine variants' \
  --scratch target/p45-scratch --output target/p45-variants-smoke.json
python3 experiments/p45_simulation.py --engine alignment --ffmpeg \
  --worker './target/release/examples/p45_worker --engine alignment' \
  --scratch target/p45-scratch --output target/p45-alignment-smoke.json
```

`--profile comprehensive` requests 540 cases, 20 per family. Its first long case
is one hour; subsequent long cases are 60 seconds. Long input has repeated
unrelated editorial padding and a unique marked transition. `--seed`,
`--start-index`, `--cases` and `--long-seconds` reproduce individual cases or
contiguous shards. A partial shard cannot pass the full-family gate. Long input
outside a library's supported bounds remains an error row; it is not silently
shortened or retried through another engine.

## Construction and separation

The generator builds two independent complete known-fill references and source
votes before selecting or transforming local audio. Known alternatives appear
in the profile. A genuinely unseen sponsor fill is independently generated and
never inserted into that profile. Editorial substitution changes both PCM and
construction labels; editorial islands split the sponsor truth around the
replacement. Labels model independently established provenance, not automatic
independence verification.

Families cover known originals and variable-length alternatives, multiple
breaks, complete and separately marked back-to-back ads, gain, fixed slow/fast
speed changes, nonlinear drift, one-sided intro/outro, inside-only context,
independent 64/96 kb/s MP3 round trips, late listener duplicates, alternatives at
conflicting intervals, 400 ms and 20 ms editorial islands, unseen fills, editorial
replacement, disagreeing votes, duplicate votes, single votes, absent slots,
incomplete input, unrelated audio, work exhaustion and long input. Marks are
3.2-4.4 seconds, with 2.6-3.2 seconds of ordinary outside context. These marks
meet the approximate API's predeclared minimum inside duration; they do not
redefine the older short-fill benchmark.

Speed uses linear interpolation at ratios 0.973/1.027. Nonlinear drift uses a
monotone source-clock curve with coefficient 0.025. Truth comes from inverting
that construction curve, never from matcher endpoints. MP3 round trips encode
at 48 kHz, an integral multiple of the 8 kHz source clock, then decode at 8 kHz.
They must preserve decoded sample count or the row is an error. The earlier
44.1 kHz construction added two decoded samples at index 93; historical reports
retain that generation error. No samples are trimmed or padded to repair truth.
Missing `--ffmpeg` leaves codec rows `not-run` and fails full measurement coverage.

The worker receives opaque reference/local paths, known reference marks and
source votes, explicit context/work options and input completeness. It receives
no truth, seed, family, expected outcome or listener labels. Sample positions are
integer half-open mono 8 kHz decoded-PCM coordinates. The new transport is local
JSONL schema 45, not a protocol change. It rejects unknown fields and oversized
requests, finalizes only complete input and remains usable after invalid lines.
Diagnostics omit local paths.

For variants, `predicted` contains only `StrongCandidate` intervals. Review-only
candidates and withholding reasons remain visible in evidence. Raw per-reference
acoustic editorial overlap is also reported, summed across references (duplicate
proposals can therefore count the same sample more than once). Disagreement,
single-source and duplicated-source votes must not produce strong candidates.
For alignment, `predicted` contains acoustic interiors only; community votes are
not evaluated. Each known alternative is searched explicitly. Different
intervals for one break withhold that break, and overlapping break interiors
withhold the request. A shared work budget bounds all searches. This aggregation
is benchmark adapter behavior, not a new library matching algorithm.

## Metrics and gates

Rows retain sponsor hit/miss samples, editorial-loss samples, wrong candidates,
ordered one-to-one boundary errors, unmatched intervals, status, reasons,
evidence, reported comparison `work`, requested `maxWork` and logical PCM bytes.
A wrong candidate overlaps any editorial sample. Alignment's inward-trimmed
evidence can produce a safe positive while
still missing sponsor samples; `fullSponsor` and `safePositive` remain separate.
A supported positive requires full sponsor coverage for variants, or at least
90% coverage of every truth interval for alignment, always with zero editorial
loss. The known control gate requires at least 95% supported positives
independently for known original, known alternative, multi-break, complete
adjacent ads, gain and re-encoding. A hit on just one break cannot pass a
multi-break control. Alignment's gate never implies full sponsor coverage.

The full gate requires all families measured, every requested row measured,
zero errors, zero editorial loss, zero wrong/forbidden candidates, alignment
comparison work within the requested budget, the known control recall gate and
unchanged source/worker digests. Unsupported edge inputs and library bounds remain
visible errors and can make that gate fail. The `safety` gate checks measured-row
safety, alignment work budgets and source stability; `smoke` adds the requested
known controls; `ci` scores every family and permits only the explicit
expected API rejections described above; `report` saves failures but exits successfully. The
`phone` gate requires the full gate plus the budget checks below. Reports always
retain all checks regardless of exit policy.

`resolveMs` includes scratch WAV writes, transport, reference marking and local
matching. `workerWallMs` measures only the Rust request. Linux worker CPU uses
`/proc/self/stat` ticks and `getconf CLK_TCK`; short requests have tick-sized
quantization. CPU is missing rather than invented when unavailable. Worker RSS
uses Linux `VmHWM`, a cumulative high-water mark across the persistent process.
Parent RSS is reported separately; it includes Python, fixture construction and
all PCM references. It is not native matcher memory. Codec/generation time is
separate from resolution but included in total wall time. Run fresh processes
for comparable memory results.

The phone proxy requires p95 request wall and worker CPU at most 2,000 ms and
worker peak RSS at most 128 MiB. It is a fixed budget comparison on the measured
host, not a phone measurement. Whole-episode memory, worst latency and long-case
rows remain available even when p95 passes. Alignment work counts include
spectral comparisons and detail sample pairs, not feature extraction or elapsed
CPU. If a complete detail window would exceed the remaining budget, alignment
withholds and reports the entire budget as spent. Every completed,
non-error alignment response must report a nonnegative integer work count at
most its input budget; missing or malformed counts are errors. Incomplete input
and API rejections can omit work. Reported work
must stay within budget even when the worker abstains. The deliberately exhausted
`work-limit` family has a budget of 10 and must return no candidates. Full, CI,
safety, smoke and phone gates enforce these bounds; `report` retains failures
while exiting successfully. Variants has no caller-settable comparison budget
and is exempt from these alignment-only checks.

The Python tests include simulated candidate/overrun negatives and both profile
defaults without running long fixtures. Setting `SOUNDSKIP_P45_WORKER` to a trusted
built executable also checks real alignment exhaustion and a known-positive
control. `SOUNDSKIP_P45_FFMPEG=1` enables round-trip checks of all 20 comprehensive
codec fixtures, including index 93, without matching or long-input reruns.
Without these variables, their respective integration tests are skipped.

Each report records generator/library/worker source digests, binary digest,
Python/codec versions, seed, command, per-case PCM hashes and source stability.
Source snapshots must be kept fixed throughout a run. Errors stay errors; no
failed matcher result becomes an abstention. Output files and generated media
belong in local scratch or `target/`, never in the repository. Committed result
summaries must identify their source snapshot or integrated commits.
