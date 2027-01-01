# Independent P4.5 results

The original matchers lost editorial audio. After adding checks inside the
marked interval, neither profile returned a wrong candidate on the measured
cases below. **The full variants gate still failed**, and the older broad
replacement test still misses its recall target. All runs use synthetic audio.
They do not establish safety on podcasts or authorize automatic skips.

## After the interior checks

These runs use seed 20260405 and the corrected 48 kHz MP3 fixture. Encoding
rates differ from the earlier baseline, so changes in codec recall cannot be
attributed solely to the matchers. All source and worker hashes stayed stable
within each run. See the [simulation procedure](p45-simulation.md) for the
coverage definitions and work limits.

### Variants

Of 540 requests, **480 were measured, 180 resolved and 300 abstained**.
The other 60 lacked the two required outside contexts (intro, outro or
inside-only). These are API errors, not safe abstentions. The CI gate accounts
for those rejections and passed. The full gate requires all cases measured
and failed.

- Zero wrong candidates, zero editorial loss in proposals or raw reference
  intervals. Sponsor coverage was 7,254,240 samples with 10,277,564 missed.
- Each of the six known controls covered all sponsor samples in 20/20 cases:
  original, alternative, multiple breaks, complete adjacent ads, gain and MP3.
  The multi-break baseline covered both breaks in only 7/20.
- No proposals for unseen fills, speed changes or drift. All twenty 20 ms
  substitutions were withheld. A [separate 10 ms test](../docs/variants.md#retained-edge-diagnostic)
  reproduces an earlier failure that survived the first per-window check.
- The median request took 79 ms, p95 231 ms. Peak worker RSS was 3,801,088
  bytes. The one-hour request took **30.767 s wall, 28.460 s CPU**, missing
  the 30 s wall target while other checks ran. Three additional runs of
  index 26 took 41.976, 46.370 and 46.261 s wall (median 46.261 s), with
  29.400, 29.460 and 29.490 s worker CPU. All three missed the wall target.
  The shared host was not isolated for timing. To repeat, add
  `--start-index 26 --cases 1 --long-seconds 3600 --gate safety` to the
  variants command and use a fresh report path each time.

### Alignment

The first corrected 270-case replay used 60-second long controls. All 270
were measured. No wrong candidates or editorial loss, but only **8/10**
multi-break cases reached the required per-break coverage. The other two
exhausted the comparison budget. Both quality gates failed. Sponsor coverage
was 5,459,184 samples with 3,306,078 missed. The other five known controls
reached 10/10 each. The phone proxy also failed (p95 7,344 ms wall, 4,450 ms
CPU). Alignment rejects recordings longer than ten minutes.

[Stopping at an exact correlation maximum](../docs/alignment.md#exact-maximum-refinement-replay)
saved comparison work without increasing the 20-million limit. Rerunning
the same 270 cases after that change gave **168 resolutions, 102 abstentions,
zero errors, zero wrong intervals and zero editorial loss**. Both quality
gates passed. All six controls reached 10/10, including multiple breaks.
The two previously exhausted cases (137 and 164) now resolved. Fast playback
and drift still missed one case each. Alignment covered 5,585,080 sponsor
samples and missed 3,180,182. Its shorter proposed intervals are intentional:
the test requires at least 90% coverage of each sponsor interval, not the
complete coverage required of variants.

The phone proxy still failed (p95 4,359 ms wall, 4,340 ms CPU; peak worker
RSS 21,430,272 bytes). This is an offline experiment. The 60-second control
does not test performance on a one-hour recording.

Reproduce the two corrected cohorts with the release worker:

```sh
cargo build --locked --release --example p45_worker
mkdir -p target/p45-scratch
python3 experiments/p45_simulation.py --engine variants --profile comprehensive \
  --ffmpeg --gate ci --worker './target/release/examples/p45_worker --engine variants' \
  --scratch target/p45-scratch --output target/variants.json
python3 experiments/p45_simulation.py --engine alignment --profile comprehensive \
  --cases 270 --long-seconds 60 --ffmpeg --gate ci \
  --worker './target/release/examples/p45_worker --engine alignment' \
  --scratch target/p45-scratch --output target/alignment.json
```

## Historical baseline

The independent seed-20260405 runs found **18 wrong strong candidates / 360 ms
editorial loss in 540 variants cases** and **two wrong acoustic interiors / 40 ms
editorial loss in 270 alignment cases**. Variants also missed complete second
breaks; alignment exceeded the fixed phone latency proxy. Both larger full gates
**FAILED**. The smaller alignment smoke passed quality but did not establish
safety across the larger seed sweep. The older broad replacement target
remains **FAILED, 400/600**; its separate known-inside smoke remains 14/14. Neither
historical outcome was rerun or replaced here.

## Source and checks

Host: Linux aarch64, four logical CPUs, Python 3.11.18 and FFmpeg 9.0.2.
Measurements use a fixed archive of integrated SDK commit
`119d9da2d24c3862281a661d80593f65de965f90`, with the additive benchmark worker and
runner. No library code, thresholds, seed or fixture construction changed during
the runs. All source/binary stability checks passed. Rust release worker build,
two worker protocol tests and example Clippy with warnings denied passed.
Python checks passed 55 tests, with four existing skips; 19 belong to the new
construction/metric suite.

An evaluator audit caught a gate bug before CI wiring: any safe hit originally
counted as a positive even when another known break was entirely missed. The
corrected gate requires full sponsor coverage for variants and at least 90% of
every truth interval for alignment. A regression test covers partial multi-break
hits. The raw rows and predictions are unchanged. Original reports remain in
local scratch; separate `*-corrected.json` reports record the scoring correction
and evaluator digest. All quality results below use the corrected gate. The
initial narrow CI PASS is withdrawn.

Reproduce the smoke using [p45-simulation.md](p45-simulation.md). The six-case
`--cases 6 --gate smoke` command is a fast **RED** guard on this SDK commit,
because the known multi-break case is incomplete. Do not weaken that gate or
remove the case to claim that P4.5 coverage passes. Unit/protocol checks pass;
this recall guard identifies a separate limitation.

## Smoke outcomes

| Measurement | Variants | Alignment |
| --- | ---: | ---: |
| Requested / measured | 27 / 24 | 27 / 27 |
| Resolved / abstain / error | 10 / 14 / 3 | 17 / 10 / 0 |
| Strong/acoustic wrong candidates | 1 | 0 |
| Editorial loss | 20 ms | 0 ms |
| Sponsor missed | 65,155.5 ms | 38,394.75 ms |
| Corrected full quality gate | **FAILED** | **PASSED** |
| p50 / p95 request wall | 81.1 / 227.5 ms | 1,269.8 / 4,331.0 ms |
| Worst request wall | 476.8 ms | 7,748.0 ms |
| p95 worker CPU | 220 ms | 4,320 ms |
| Worker peak RSS | 3.56 MiB | 16.61 MiB |
| Parent peak RSS | 30.12 MiB | 29.61 MiB |
| Phone budget proxy | Passed resource checks only | **FAILED latency** |

Resource checks do not override safety/coverage failure. The phone gate requires
both quality and resource checks, so neither engine passes that combined gate.
These are host measurements, not measurements on a phone. Rust CPU uses Linux
ticks; worker RSS is a persistent-process high-water mark. Python generation and
codec costs are excluded from request timing but included in run wall time.

### Coverage and safety details

- Known original, unequal-length known alternate, complete adjacent ads, gain
  and independently encoded fills resolved safely in both engines. The unseen
  fill was never present in the reference profile and withheld in both. This is
  known-fill coverage, not replacement-ad classification.
- Multi-break index 2 has sponsor intervals `[24000,58720)` and
  `[78720,110240)`. Variants returned only the first, missing 31,520 samples
  (3,940 ms). Both second-break references recognized the same known material,
  but proposed `[78752,110272)` and `[78720,110240)`. Exact disagreement
  withholding prevented a 32-sample editorial overrun and lost the entire
  second break. The gate counts that loss; it is not a successful multi-break
  control. Alignment matched both, trimming 4,540 sponsor samples inward.
- Small editorial-island index 16 replaces `[35120,35280)` with independently
  generated editorial noise. Variants proposed `[21120,49120)` as
  `StrongCandidate`, covering all 160 editorial samples. The complete marked
  inside consistency check did not detect this 20 ms edit. Alignment withheld.
  Both engines withheld the 400 ms island and full editorial replacement.
- Variants raw per-reference editorial overlap totaled 24 ms, including the
  suppressed 4 ms second-break disagreement. Strong-candidate editorial loss
  was 20 ms. Reference totals can count duplicate proposals more than once.
- Variants intro, outro and inside-only references produced explicit API errors
  for missing source context. They remain errors, not abstentions. Alignment
  resolved these with explicit `AtLeastOne` or `InsideOnly` options. Both engines
  withheld incomplete input before finalization.
- Alignment resolved slow/fast interpolation and nonlinear drift in this smoke;
  variants withheld. Approximate interiors miss roughly 280-300 ms per known
  interval. Full sponsor coverage is not claimed by alignment's positive gate.
- Duplicate listener and alternatives at inconsistent listener locations
  withheld in both. Disagreeing/duplicate/single-source votes produced no
  variants strong candidates. Alignment returned acoustic evidence for those
  known sounds without evaluating community votes; it does not classify them
  as sponsors or authorize a skip.
- Alignment exhausted the explicit 10-comparison request budget without a
  candidate, but still used about 641 ms wall / 630 ms CPU for bounded feature
  extraction. A comparison cap is not a CPU budget. Variants has no caller-set
  comparison budget.
- The 60-second long case resolved in both: variants 477 ms request wall,
  alignment 7,748 ms. Alignment multi-break and separately marked adjacent ads
  also exceeded the fixed 2-second request target. No latency target changed.

## Larger baseline runs

| Measurement | Variants | Alignment |
| --- | ---: | ---: |
| Requested / measured | 540 / 479 | 270 / 269 |
| Cases per family | 20 | 10 |
| Long input | One hour, then 19 x 60 s | 10 x 60 s |
| Resolved / abstain / error | 197 / 282 / 61 | 170 / 99 / 1 |
| Wrong candidates / editorial loss | 18 / 360 ms | 2 / 40 ms |
| Sponsor missed | 1,268,975.5 ms | 390,546.25 ms |
| Corrected full quality gate | **FAILED** | **FAILED** |
| p50 / p95 request wall | 80.9 / 228.4 ms | 1,283.6 / 4,356.6 ms |
| Worst request wall | 30,775.3 ms | 9,239.5 ms |
| p95 / maximum worker CPU | 220 / 28,950 ms | 4,340 / 8,220 ms |
| Worker / parent peak RSS | 3.58 / 299.47 MiB | 16.92 / 31.63 MiB |
| Total run wall | 127.3 s | 480.5 s |

Every wrong candidate belongs to the 20 ms editorial-island family, whose
indices are `16 + 27*k`. Variants accepted 18/20: indices
16, 43, 70, 97, 124, 151, 178, 232, 259, 286, 313, 340, 394, 421, 448, 475, 502,
529. Alignment accepted 2/10: **43 and 97**. Their independent seeds are
24,763,752 and 30,419,118. At index 43 the editorial interval is
`[38160,38320)` and alignment returns `[22974,53504)`; at index 97 the editorial
interval is `[36160,36320)` and alignment returns `[23102,49280)`. Inward edge
trimming does not protect an internal editorial substitution.

Variants known-original, known-alternate, complete-adjacent and gain controls
covered every sponsor sample in 20/20 cases each; multi-break covered all breaks
in only **7/20**. Codec controls were 19/20. Alignment covered at least 90% of
every sponsor interval in 10/10 original, alternate, multi-break,
complete-adjacent and gain controls; codec was **9/10**, below the fixed 95%
per-family gate. All measured unseen-fill, duplicated-listener and
conflicting-alternative cases withheld. Raw variants reference overlap was
416 ms, compared with 360 ms in strong candidates.

Of variants' 61 errors, 60 are visible unsupported-reference-context operations
(20 each intro/outro/inside-only); one is codec generation at index 93. Alignment's
one error is the same codec-generation case: decoded sample count changed, so
the harness refused to reuse timing truth. It did not move labels, truncate
samples or call the case an abstention. It remains an unexpected error in those
reports. All requests, errors and sponsor misses remain in reports.

Those baseline codec fixtures encoded at 44.1 kHz. A later fixture-only correction
uses 48 kHz to keep resampling ratios integral. Decode-only regression checks of
all 20 comprehensive codec cases preserve every input length and truth interval,
including index 93, without trimming or padding. The baseline results above were
not rerun or replaced; the correction makes no claim about matcher coverage.

The variants hour case resolved safely with full sponsor coverage but took
30,775 ms request wall, exceeding the historical 30,000 ms long target; that
limit is not relaxed. A separate alignment hour replay returned an explicit
600-second-bound API error, zero candidates, and 3,820 ms sponsor miss. It used
about 2,631 ms request wall / 980 ms worker CPU and 111.53 MiB worker high-water
RSS while reading/rejecting input. That replay is expected ineligible, not a
measured match or a false abstention. It does not demonstrate hour-long
alignment support.

### Commands and CI

The recommended single command runs both 27-case guards plus 20 independently
seeded 20 ms island probes per engine. It never stops at the first failure and
retains every report, the strict full-gate result, resource measurements and a
summary manifest. Use a fresh output directory for each baseline/fix run:

```sh
python3 experiments/p45_ci.py \
  --worker target/release/examples/p45_worker \
  --scratch target/p45-scratch --output-dir target/p45-ci
```

The driver includes indices 16, 43, 70, 97 and the remaining `16 + 27*k` indices
through 529 for both engines. No repeated seed is selected from listener truth.
The following individual commands reproduce its main gates and known failures.
Run the 27-case guard for each engine after building the worker:

```sh
python3 experiments/p45_simulation.py --engine variants --ffmpeg --gate ci \
  --worker './target/release/examples/p45_worker --engine variants' \
  --scratch target/p45-scratch --output target/p45-variants-27.json
python3 experiments/p45_simulation.py --engine alignment --ffmpeg --gate ci \
  --worker './target/release/examples/p45_worker --engine alignment' \
  --scratch target/p45-scratch --output target/p45-alignment-27.json
```

Also replay the known alignment safety failures, independently retaining each
report. These negative safety shards may abstain, but may not lose editorial
samples. The 27-case known-positive controls prevent an always-abstaining engine
from passing the combined guard.

```sh
for index in 43 97; do
  python3 experiments/p45_simulation.py --engine alignment --gate safety \
    --worker './target/release/examples/p45_worker --engine alignment' \
    --start-index "$index" --cases 1 --scratch target/p45-scratch \
    --output "target/p45-alignment-island-$index.json"
done
```

The final direct 27-case variants CI run exited 1 with all requests accounted,
three expected-ineligible errors, zero unexpected errors, and failing safety and
multi-break recall. Direct alignment 43/97 safety replays each exited 1 with
20 ms loss. None of these failures was waived.

Reproduce the measured larger runs and explicit bound replay:

```sh
python3 experiments/p45_simulation.py --engine variants --ffmpeg --gate report \
  --profile comprehensive \
  --worker './target/release/examples/p45_worker --engine variants' \
  --scratch target/p45-scratch --output target/p45-variants-540.json
python3 experiments/p45_simulation.py --engine alignment --ffmpeg --gate report \
  --profile comprehensive --cases 270 --long-seconds 60 \
  --worker './target/release/examples/p45_worker --engine alignment' \
  --scratch target/p45-scratch --output target/p45-alignment-270.json
python3 experiments/p45_simulation.py --engine alignment --gate report \
  --start-index 26 --cases 1 --long-seconds 3600 \
  --worker './target/release/examples/p45_worker --engine alignment' \
  --scratch target/p45-scratch --output target/p45-alignment-hour.json
```

To request 540 alignment cases within its duration bound, change `--cases 270`
to `--cases 540`, retaining `--long-seconds 60`. That larger alignment command
was not run here. Use `--gate ci` or `--gate full` instead of `report` to make
quality failures determine exit status; report-only exits zero while retaining
all failing checks.

`ci` separates documented ineligibility without erasing it: eligibility is
predetermined from reference context and API duration bounds, then only an exact
documented error with zero candidates can be accounted as an expected rejection.
Rows remain `error`, measured counts remain unchanged, and the full gate remains
strict. Unexpected errors, missing codec runs, loss in any scored case, missing
families, source changes or inadequate supported control coverage still fail CI.
New limits must not be inferred from observed failures or introduced to waive a
regression. The older six-case guard omits the editorial-island family and is
not sufficient as the safety CI job.

## Repeated-island CI driver baseline

The single-command driver completed all **42 runs** on the same integrated
baseline, retained every full report and returned **exit 1**. Each engine has
46 unique cases: its 27-family smoke plus 19 additional island seeds, with the
repeated index 16 deduplicated. No repeated prediction disagreed; source and
worker digests stayed fixed across all runs.

| Unique CI cohort | Variants | Alignment |
| --- | ---: | ---: |
| Recorded / requested | 46 / 46 | 46 / 46 |
| Island seeds tested | 20 | 20 |
| Wrong island candidates | 18 | 7 |
| Editorial loss | 360 ms | 140 ms |
| Errors / expected-ineligible errors | 3 / 3 | 0 / 0 |
| Selected sub-gates failed / executed | 19 / 21 | 7 / 21 |

The expanded alignment island failures are **43, 97, 421, 448, 475, 502 and 529**,
each losing 20 ms. The earlier 270-case alignment run exercised only the first
ten island seeds and therefore found only 43/97. This repeated safety sweep is
a separate cohort, not a new 540-case alignment accuracy claim. The driver
preserves each main full-gate result, including the passing 27-case alignment
gate, alongside every failing island safety gate. No failure was waived.

Full reports and `summary.json` remain in designated local scratch under
`coverage-ci-baseline/`; prior raw and corrected large-run reports remain
untouched. Driver SHA-256:
`0b8ea7d66207a0a57514b7d49f7439dcd11db286c0b33722d1c6d079708e8e9d`.
Use a new output directory for measurements after a fix.

## Provenance

Smoke worker binary SHA-256:
`5116af21b54cc8bfbd90d1da1c0048deaa11f68faa2ad08e16a9b608a7cfaef2`.
Larger-run worker binary SHA-256:
`96de3735cc3ea1142d8b7536786adcc023c46e58702dc55a702d80ed177fa926`.
The worker differs only by a Clippy style correction. Library source hashes in
every report:

- `src/variants.rs`:
  `ab76c11f0f1b0d99752b6cd40e3954d6770d53788b7830cba7de40dda3af18fe`
- `src/alignment.rs`:
  `549506871a4cad0e2c17a3fe30369f3c5f74ffd74f3cd40e293485cb99a065bb`

Reports include every per-case PCM hash, truth interval, prediction, abstention,
error, sample loss, source digest, command and tool version. They remain local
simulation artifacts; no dataset, generated audio or binary is committed.

## Follow-up

Keep the tiny-edit strong-candidate failure visible before expanding any caller
policy. Exact alternative-boundary agreement deliberately favors safety but
reduces multi-break recall; this benchmark does not relax it. Alignment needs
substantial latency reduction for the fixed phone proxy, and its 600-second
input bound must remain explicit. All results are synthetic and local-only.
