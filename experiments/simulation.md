# Seeded simulation contract

`simulation.py` generates nonmusic noise at mono signed i16, 8 kHz, and evaluates
local candidate intervals against independent construction labels. Python 3.11+
and the standard library suffice. `--ffmpeg` enables test-only MP3 round trips
using the existing local FFmpeg installation; nothing fetches audio.

## Coverage and cost

The smoke profile generates 44 cases, two per family, with a 60-second longest
case. Comprehensive generates 2,200 cases, 100 per family, with one hour-long
case and the remaining long cases between 30 and 90 seconds. Use `--cases`,
`--seed`, and `--long-ms` to reproduce or resize a run. `--start-index` replays
an individual index or a contiguous shard; reports record these settings.
Subset replays still fail full-family coverage gates. Seeds are
`base_seed + case_index * 104729`; family order is fixed. Generation hashes,
Python/codec versions, seeds, and per-case results appear in each report. The
harness snapshots source hashes before running and fails a gate if they change
mid-run.

Families cover identical audio, variable fill lengths, absent slots, preroll,
midroll, postroll, multiple breaks, gain, peak normalization, fades, fixed speed
changes, nonlinear clock drift, independent re-encodes, repeated transitions,
duplicate renditions, full editorial replacement, editorial between unchanged
anchors, silence, unrelated content, corrupted PCM, incomplete input, and long
episodes. Break lengths, contexts, noise, gains, and timing transforms vary by
seed. Speed ratios are 0.96, 0.98, 1.02, and 1.04. Drift uses an invertible source
clock curve; truth uses its inverse rather than matcher output.

The first/last audio in preroll/postroll has no surrounding context: unsupported
boundaries should abstain. Empty slots keep explicit empty-break points.
Editorial replacement changes the label as well as PCM; a matching pair of outer
anchors must not turn that replacement into a known advertisement. Repeated
transitions require whole-listener uniqueness, not the first acceptable hit.
Incomplete input sets `complete=false`, so no pre-EOF candidate is acceptable.
Corrupt PCM is random full-scale damage, not a malformed compressed container;
existing codec/parser tests cover truncated and malformed MP3 separately.

Amplitude envelopes are intentionally easy to match and are not speech. Fades
and normalization do not model every compressor, and interpolation does not
model a phase vocoder. Comprehensive tests cover these constructed failures,
not the distribution of podcast renditions. No real-world accuracy estimate
follows from a passing run.

Only the current reference/local PCM pair and report rows remain in memory.
No generated assets are committed. The built-in backend and Python plugins run
in-process. A Rust worker starts once per run, reusing two scratch WAV paths;
there is no process per matching case. Each codec case uses four FFmpeg
processes for independent reference/local encode/decode at 64/96 kb/s: 8 codec
processes in smoke, 400 in comprehensive. Codec generation is outside
`resolveMs` but inside total wall time. Without `--ffmpeg`, those cases remain
explicitly `not-run`, and the full-coverage gate fails.

## Gates and measurements

Default regression thresholds are zero wrong candidates, zero editorial
milliseconds covered, zero negative cases with candidates, zero errors, all
requested cases measured, and at least one measured case in every family. At least 95% of the easy cases must resolve with
full sponsor coverage and no editorial loss. This prevents an always-abstaining
control from passing. Easy cases are identical, variable-fill, midroll,
multi-break, gain, and normalization. Hard cases may abstain without a recall
penalty, but their missed sponsor milliseconds remain in the report. Absence,
edge boundaries, speed, drift, and re-encoding never justify a fallback after
ambiguous exact matching.

The safety metrics reuse [the paired-file definitions](benchmark.md):
`wrongCandidates` counts each proposed interval with any editorial overlap;
`editorialLossMs` sums that overlap. Per-case rows include missed/hit sponsor
milliseconds, ordered one-to-one boundary assignments, unmatched intervals,
and wrong candidates at empty-break points. All times are integer half-open
decoded-PCM milliseconds, never raw MP3 frame or player timestamps.

P95 end-to-end matcher time must stay below 2,000 ms, longest long-case matching
below 30,000 ms, and process high-water RSS below 512 MiB. Override these
machine-dependent budgets explicitly with `--max-resolve-ms`,
`--max-long-resolve-ms`, and `--max-rss-mib`. `resolveMs` includes feature
extraction, marking, search, and, for a worker, scratch WAV writes and transport.
Generation and codec costs, including generation failures, have their own
`generationMs`; total `wallMs` includes everything. Rows also retain logical PCM bytes and local duration.

RSS uses Unix `getrusage`: Linux reports KiB, macOS bytes. In-process runs report
the Python process high-water mark, including generators, PCM, and interpreter.
Worker runs conservatively add parent and largest-child high-water marks; this
is an upper accounting estimate, not a simultaneous process-tree measurement.
FFmpeg descendants can contribute to that child maximum. These tools currently
require Unix, as does the older runner. Measure fresh processes when comparing
memory or timing; previous allocations can retain a high-water mark.

Errors remain `error` rows with diagnostics, never abstentions. Invalid,
overlapping, out-of-range, noninteger, or pre-EOF candidates fail the contract.
The envelope prototype is deliberately unsafe on editorial-in-gap cases, so
its expected exit status is 1. `--backend abstain` is a metric control and also
fails recall. Thresholds express local test policy, not confidence probabilities.
No backend emits player commands or contributions.

## Known-inside smoke gate

`--check-known-inside` selects a separate exit gate for a worker smoke run with
`--ffmpeg`. Build and run the strict Rust acoustic worker from the SDK checkout:

```sh
cargo build --offline --locked --release --example simulation_worker
python3 experiments/simulation.py --profile smoke --ffmpeg --check-known-inside \
  --worker './target/release/examples/simulation_worker --engine acoustic' \
  --output /tmp/rust-known-inside-smoke.json
```

The flag changes only which gate determines exit status. Both console JSON and
the saved report retain the complete broad `totals`, `checks`, and `passed`
result, plus `broadGateResult` (`PASSED` or `FAILED`). `knownInside` contains the
separate measurements and checks; `exitGate` identifies the exit policy. Without
the flag, the broad result still determines exit status. Comprehensive runs,
non-worker runs, and runs without `--ffmpeg` reject the flag.

The known-inside gate requires zero errors, omissions, wrong candidates,
editorial-loss milliseconds, or negative-family predictions across the entire
suite, with all families measured. Existing latency, memory, and unchanged-source
gates also apply. At least 95% of the known-inside cohort must be fully correct,
both overall and independently in each family: identical, midroll, gain,
normalization, fades, reencode, and long. The 95% threshold is fixed and does not
follow `--min-easy-recall`. A positive requires `resolved`, positive sponsor-hit
milliseconds, zero sponsor miss, and zero editorial loss. Empty resolved results
and abstentions cannot count as positives. Requested but unmeasured cases remain
in the cohort denominator; a missing family has zero recall. Default smoke has
14 cohort cases, two per family.

Strict acoustic smoke resolves 14/14 cohort cases while its broad easy recall
remains **FAILED**, 8/12. The recorded comprehensive result remains **FAILED**,
400/600 broad easy cases; variable-fill and multi-break account for the missed
200 cases. See [Rust engine results](results-rust.md) for all measurements. The
separate smoke gate does not relax those failures, change their thresholds, or
establish support for replacement ads. All rows and missed sponsor milliseconds
remain visible, including families outside the known-inside cohort. Passing this
synthetic check is neither a real-world accuracy estimate nor permission to skip.

## Attaching Rust APIs

Keep the benchmark adapter outside the library's public wire format. Do not
assume a new Rust matcher API: a small executable can translate this stable
local JSONL transport into whichever APIs integration adopts.

```sh
python3 experiments/simulation.py --profile smoke --ffmpeg \
  --worker './target/release/examples/simulation_worker --engine acoustic' \
  --output /tmp/rust-simulation.json
```

The harness writes one request line, waits for one response line, then reuses the
same paths only after that response. Paths are absolute and point to normalized
WAVs. The request deliberately omits truth, family, seed, and expected status:

```json
{"schemaVersion":1,"reference":"/tmp/.../reference.wav","local":"/tmp/.../local.wav","marks":[[2400,3400]],"clock":"decoded-pcm-ms","complete":true}
```

A response uses `status` (`resolved`, `abstain`, or `error`), `predicted`
(ordered disjoint millisecond pairs), and optional `reason`/`evidence`:

```json
{"status":"abstain","predicted":[],"reason":"ambiguous transition"}
```

Read i16 PCM, create local reference marks, feed all local blocks, and finish
only when `complete=true`. Preserve the distinction between exact and acoustic
algorithms; configure one explicitly per worker invocation. Do not turn exact
ambiguity into an acoustic retry. Normalize sample/feature times into the
declared decoded PCM clock, preserving evidence and abstention reasons. The
worker must process the full listener before accepting uniqueness. New Rust
streaming APIs can report progress internally but cannot return pre-EOF
candidates through this adapter. Print logs to stderr, flush each response,
and do not retain stale state across requests. Missing/oversized responses,
invalid JSON, nonzero exits, or a 120-second response timeout become errors.
Use only trusted local executable commands; no shell is invoked by the harness.

For bindings exposed to Python, `--plugin MODULE` imports `make_backend()` once.
Its result supplies `resolve(reference, local, marks, *, complete)`, where
reference/local are native-endian `array('h')` samples and marks are millisecond
pairs. Return the same response dictionary; an optional `close()` releases
resources. Neither adapter receives target truth. Avoid passing test labels
through environment variables or inferring labels from case ordering.
