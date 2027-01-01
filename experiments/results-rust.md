# Rust engine simulation results

The default acoustic matcher returned no wrong intervals in 2,200 simulations.
It also missed every replacement in the 200 variable-fill and multi-break cases.
That puts easy-case recall at 400/600 (67%), below the 95% target. Both
boundary-only modes proposed skipping editorial audio in the smaller smoke test.

`examples/simulation_worker.rs` connects the seeded simulation suite to the Rust
matching APIs. The default engine requires known-inside acoustic evidence.
Exact and acoustic boundary-only modes remain separate experiments. These are
candidate intervals for review, never automatic skip instructions.

## Reproduction

Run either profile from the SDK root. Both commands write a JSON report and
exit 1 when the broad recall check fails.

```sh
cargo build --locked --release --example simulation_worker
mkdir -p target/simulation-tmp
export TMPDIR="$PWD/target/simulation-tmp"
python3 experiments/simulation.py --profile smoke --ffmpeg \
  --worker './target/release/examples/simulation_worker --engine acoustic' \
  --output /tmp/rust-smoke-acoustic.json
python3 experiments/simulation.py --profile comprehensive --ffmpeg \
  --worker './target/release/examples/simulation_worker --engine acoustic' \
  --output /tmp/rust-comprehensive-acoustic.json
```

Use `--engine exact` or `--engine acoustic-boundary-only` for the other smoke
runs. Keep their reports separate. The commands need Python 3 and FFmpeg with
MP3 encoding support. `TMPDIR` needs room for at least 116 MB of WAV data for
the one-hour case; the disk-backed scratch directory avoids a small system
temporary filesystem. Generated nonmusic noise and temporary media stay outside
Git. Seed `20260404` is the suite default; smoke uses 44 cases and a 60-second
long case, comprehensive uses 2200 cases and an initial one-hour case. Later
long-family cases last 30-90 seconds. Each family has two smoke cases or 100
comprehensive cases. Re-encoding independently encodes the reference at 64 kbps
and listener at 96 kbps, at 44.1 kHz, then decodes each to mono i16/8 kHz.

All runs used unchanged gates: zero errors, omissions, wrong candidates,
editorial-loss milliseconds, or negative-family candidates; coverage of all 22
families; at least 95% fully correct easy cases; resolve p95 at most 2000 ms;
long-family maximum at most 30000 ms; aggregate RSS at most 536870912 bytes
(512 MiB); and unchanged harness sources. No threshold overrides were passed.

## Worker contract

One process reads JSONL requests and flushes one JSONL response per request.
Requests contain only `schemaVersion`, `reference`, `local`, `marks`, `clock`,
and `complete`. The worker rejects unknown fields, unsupported clocks, malformed
JSON, and invalid marks. Input allocation is bounded to 1 MiB per request.
Paths identify input WAVs only; filenames, case labels, seeds, and truth never
influence matching.

`exact` uses `soundskip::mark` and `PcmStreamResolver`. Exact reference marking
loads the reference PCM into memory; listener resolution is incremental.
`acoustic` and `acoustic-boundary-only` use `Marker`, `Fingerprinter`, and
`Scanner`, reading both WAVs in 32768-sample blocks. Acoustic reference marking
retains only the requested context and inside evidence. Every complete listener
is scanned through EOF before uniqueness is accepted. Incomplete input abstains
without finalization. Missing or ambiguous evidence abstains; exact never
retries acoustically. A withheld mark clears all proposals for that request.

The acoustic policy stays at its library defaults: minimum similarity `0.94`,
minimum margin `0.06`, and strict known-inside evidence required. These are local
score thresholds, not probabilities. Boundary-only mode disables both inside
capture and the inside requirement explicitly. Exact PCM anchors also establish
only boundaries, not the contents of the gap.

Responses retain per-mark acoustic boundary/inside scores, withheld reasons,
gap classification, sample-clock intervals, and the engine policy. Public
intervals use decoded PCM milliseconds, dividing sample positions by eight.
The 64-sample acoustic grid has nominal 8 ms quantization; it does not guarantee
an 8 ms alignment error bound and is not a raw MP3 or player clock.

## Seeded smoke

All modes measured 44/44 cases with no errors, omissions, or negative-family
candidates. Every run exited 1 under the unchanged suite gates. Strict acoustic
failed only broad easy recall. Exact and boundary-only acoustic also failed
wrong-candidate and editorial-loss gates.

| Mode | Wrong candidates | Editorial loss ms | Abstentions | Broad easy fully correct | Gain positives | Re-encode positives | Wall s | Resolve p50/p95/max ms | Peak RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | --- | ---: |
| Strict acoustic | 0 | 0 | 28 | 8/12 | 2/2 | 2/2 | 4.67 | 46.48 / 121.06 / 441.30 | 59.67 |
| Exact | 4 | 2720 | 27 | 8/12 | 0/2 | 0/2 | 2.47 | 9.21 / 22.40 / 91.54 | 59.69 |
| Acoustic boundary-only | 7 | 2740 | 20 | 10/12 | 2/2 | 2/2 | 4.62 | 45.78 / 118.39 / 437.91 | 58.22 |

Strict acoustic correctly resolved 8/8 unchanged-inside easy cases and 14/14
wider supported-context cases. Its variable-fill/multi-break fully correct
coverage was 0/4; exact achieved 4/4 and boundary-only acoustic 2/4. Strict
acoustic missed 24097 ms of labeled sponsor audio, exact 21637 ms, and
boundary-only acoustic 14789 ms. This includes deliberate abstentions on
ambiguous or unsupported input.

Each cell below is resolved/abstain. There were no errors in any family.

| Family | Strict acoustic | Exact | Acoustic boundary-only |
| --- | --- | --- | --- |
| identical | 2/0 | 2/0 | 2/0 |
| variable-fill | 0/2 | 2/0 | 2/0 |
| absent | 2/0 | 2/0 | 2/0 |
| preroll | 0/2 | 0/2 | 0/2 |
| midroll | 2/0 | 2/0 | 2/0 |
| postroll | 0/2 | 0/2 | 0/2 |
| multi-break | 0/2 | 2/0 | 2/0 |
| gain | 2/0 | 0/2 | 2/0 |
| normalization | 2/0 | 0/2 | 2/0 |
| fades | 2/0 | 1/1 | 2/0 |
| speed | 0/2 | 0/2 | 0/2 |
| drift | 0/2 | 0/2 | 0/2 |
| reencode | 2/0 | 0/2 | 2/0 |
| repeat-transition | 0/2 | 0/2 | 0/2 |
| duplicate | 0/2 | 0/2 | 0/2 |
| editorial-substitution | 0/2 | 2/0 | 2/0 |
| editorial-between-anchors | 0/2 | 2/0 | 2/0 |
| silence | 0/2 | 0/2 | 0/2 |
| unrelated | 0/2 | 0/2 | 0/2 |
| corrupt | 0/2 | 0/2 | 0/2 |
| incomplete | 0/2 | 0/2 | 0/2 |
| long | 2/0 | 2/0 | 2/0 |

Strict acoustic's matched boundary errors were all zero, with 30 unmatched truth
intervals and no unmatched predictions. Exact's one-to-one boundary absolute
p95/max were 340/340 ms, with 27 unmatched truth intervals and two unmatched
predictions. Boundary-only acoustic's boundary absolute p95/max were 4/340 ms,
with 20 unmatched truth intervals and two unmatched predictions. Editorial
islands split truth into separate intervals; a single proposal spanning both
cannot match both truth intervals.

Peak RSS is the harness's sum of Python's high-water RSS and its largest
child's high-water RSS, including the worker or codec. It includes synthetic
input allocation and is not isolated Rust matcher memory. Smoke measurements
ran alongside the first comprehensive attempt; latency is observational rather
than an idle-runner baseline.

Exact and boundary-only acoustic each proposed both full editorial substitutions
(2320 ms loss) and both editorial-island gaps (400 ms loss). Boundary-only
acoustic additionally leaked 20 ms of editorial audio across three multi-break
proposals, with up to 4 ms boundary error. Those small grid errors still count
as wrong candidates. Strict acoustic abstained on both editorial families.

## Strict comprehensive

The disk-scratch rerun measured all 2200 cases, including the one-hour listener,
with zero errors or omissions. It returned 800 resolved results (100 empty
removed gaps) and 1400 abstentions. No candidate overlapped editorial audio;
wrong candidates, editorial loss, negative-family candidates, and empty-break
errors were all zero. The broad suite still exited 1: easy recall was 400/600
(66.67%), below its unchanged 95% gate. Every other suite gate passed.

Unchanged-inside easy recall was 400/400; wider supported-context recall was
700/700. Gain, normalization, fades, and independent MP3 re-encodes each yielded
100/100 fully correct positives. Variable-fill and multi-break coverage was
0/200 fully correct, with 491400 ms of missed sponsor audio. Speed/drift yielded
0/200 candidates. Both editorial families abstained on all 100 cases each.

Wall time was 297.01 seconds, including 117.09 seconds of input generation and
codec work. Resolve p50/p95/max were 46.88/177.23/27666.85 ms. The one-hour case
was fully correct and took 27.667 seconds, below the 30-second long-case gate.
Peak aggregate RSS was 511803392 bytes (488.09 MiB), below the 512 MiB gate but
close enough to require continued monitoring. Neither timing nor RSS isolates
the matching engine from the harness.

A second complete run with the same seed during concurrent builds reproduced
the coverage and error counts, including 700/700 known-inside positives.
Its one-hour case took **79.201 seconds**, failing the 30-second target.
Median and p95 resolution times were 69 and 367 ms. The latency target
has not been met consistently.

After caching the 512 analysis-window coefficients, the one-hour case took
**18.941 seconds** in a full rerun. Median and p95 resolution times were
33.7 and 152 ms, with 489 MiB aggregate peak RSS. All 2,200 per-case records
matched the preceding run exactly apart from timing, including scores and
withholding reasons. The broad command still exited 1 on easy recall alone.
These runs differed in machine load. For a shorter comparison on the same
machine, run:

```sh
cargo test --release --locked --test acoustic seeded_noise_acoustic_benchmark -- --ignored --nocapture
```

On 120 seconds of seeded noise, the median across three paired runs fell from
402 to 247 ms for fingerprint extraction. Scanning existing fingerprints took
about 101 ms in both versions.

All 700 matched interval pairs had zero start/end error. There were 1499
unmatched truth intervals and zero unmatched predicted intervals. Sponsor hit
was 716640 ms; sponsor miss was 1408164 ms. Abstentions therefore carry a large
coverage cost despite the absence of observed editorial loss.

Every family had 100 cases; errors, wrong candidates, and editorial loss were
zero in every row. Unmatched counts refer to truth intervals, not cases.

| Family | Resolved | Abstain | Sponsor miss ms | Unmatched truth intervals |
| --- | ---: | ---: | ---: | ---: |
| identical | 100 | 0 | 0 | 0 |
| variable-fill | 0 | 100 | 120180 | 100 |
| absent | 100 | 0 | 0 | 0 |
| preroll | 0 | 100 | 95520 | 100 |
| midroll | 100 | 0 | 0 | 0 |
| postroll | 0 | 100 | 94460 | 100 |
| multi-break | 0 | 100 | 371220 | 302 |
| gain | 100 | 0 | 0 | 0 |
| normalization | 100 | 0 | 0 | 0 |
| fades | 100 | 0 | 0 | 0 |
| speed | 0 | 100 | 96571 | 100 |
| drift | 0 | 100 | 100043 | 100 |
| reencode | 100 | 0 | 0 | 0 |
| repeat-transition | 0 | 100 | 205680 | 200 |
| duplicate | 0 | 100 | 198800 | 200 |
| editorial-substitution | 0 | 100 | 0 | 0 |
| editorial-between-anchors | 0 | 100 | 75960 | 199 |
| silence | 0 | 100 | 0 | 0 |
| unrelated | 0 | 100 | 0 | 0 |
| corrupt | 0 | 100 | 0 | 0 |
| incomplete | 0 | 100 | 49730 | 98 |
| long | 100 | 0 | 0 | 0 |

An earlier 2200-case attempt used the system temporary filesystem and retained
one `OSError: [Errno 28] No space left on device` at case `00021-long`. The
one-hour WAV pair requires 115200000 bytes; the temporary filesystem had only
about 95 MiB free. The worker never resolved that case. That attempt reported
one error, 799 resolved, 1400 abstained, zero wrong candidates/editorial loss,
699/700 supported-context recall, 261.60 seconds wall time, 173.77 ms resolve
p95, and 488.69 MiB aggregate peak RSS. Its `noErrors` and broad `easyRecall`
gates both failed. It is not a successful long-coverage run and was not silently
retried or combined with the disk-scratch rerun.

The measured artifacts are `rust-smoke-{acoustic,exact,acoustic-boundary-only}.json`,
`rust-comprehensive-acoustic.json` (the failed attempt), and
`rust-comprehensive-acoustic-disk.json` (the complete rerun), retained outside
Git. All reports recorded the same release worker SHA-256
`24f0a5d67f60f16871484537ea2545d8d24cafa6707034865bfadd222f74b4be` and
harness SHA-256 `a7ba5077629b22f9e66a838c51ff64f34339b8f22b41d4e2c8cf575f133fe72c`.
Both full runs verified that the harness sources stayed unchanged. Reports keep
all per-case decisions, evidence, errors, and boundary metrics; generated media
are discarded after each response/run.

## Interpretation and guard checks

The suite's easy-family recall denominator includes variable-fill and
multi-break replacements. Strict known-inside matching should abstain on
unknown replacement audio, so that broad coverage gate must remain visible even
when conservative known-inside recall is high. Report the unchanged-inside easy
cohort (`identical`, `midroll`, `gain`, `normalization`) separately. A wider
supported-context cohort also includes `fades`, `reencode`, and `long`.
Preroll/postroll lack required outside context. Speed and drift remain separate
robustness measurements. Abstentions still contribute missed sponsor duration
and unmatched truth boundaries.

Whole-gap spectral evidence is conservative evidence, not proof that every
sample is unchanged or that content is an advertisement. Editorial replacement
between two valid outside anchors is a particular risk for boundary-only
proposals; editorial islands within a mostly matching gap also need measurement.
Zero observed editorial loss on generated cases cannot establish safety on
recordings outside this suite.

See [the simulation guide](simulation.md) for regression checks. They measure
how often the matcher recognizes known audio and whether it proposes skipping
editorial content. Passing those checks does not meet the broader target for
replacement ads. Report both results.
