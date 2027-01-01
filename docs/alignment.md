# Local rate and drift alignment

`alignment` is an opt-in experimental matcher for complete decoded mono 8 kHz PCM
slices. Its separate document and API never invoke exact, acoustic or variant
matching. An interval is approximate matching evidence, not permission to skip.
No audio leaves the process.

```no_run
use soundskip::alignment::{self, ContextRequirement, Options};
# fn example(reference: &[i16], local: &[i16]) -> Result<(), alignment::Error> {
let document = alignment::mark(reference, 32_000, 64_000)?;
let report = alignment::align(&document, local, Options::default())?;
// Edge or missing-context use requires an explicit policy choice.
let edge_options = Options {
    context: ContextRequirement::AtLeastOne,
    ..Options::default()
};
# let _ = edge_options;
# Ok(())
# }
```

## Evidence and bounds

`Document` retains local spectral features and a low-pass waveform for temporal
verification, not protocol JSON. Treat both as local audio-derived data. Marks need
2.416 to 120 seconds of inside material. Reference and local slices each have a
600-second limit. The caller owns decoding, the 8 kHz clock and input completeness;
this batch API cannot detect a caller passing an unfinished slice.

The default requires both outside contexts. Explicitly choose `AtLeastOne` for an
intro, outro or missing one-sided context, or `InsideOnly` when no outside context
is available. `InsideOnly` omits outside searches; `AtLeastOne` stops after its
first verified context. Every mode still requires
individually unique evidence across the entire inside span. Outside context never
rescues unknown or ambiguous inside material. Each available reference context
spans 880 ms.

The matcher searches all local feature positions and a fixed local/reference
*duration* ratio grid from 0.94 to 1.06 in 0.01 increments. A ratio above one means
slower playback with more local samples. Rate-corrected analysis windows compensate
for pitch changes from resampling. The reference hop is 16 ms, the local search
hop 8 ms, and each window spans 128 ms before rate correction. Features summarize
16 spectral bands from about 16 Hz to 2 kHz, removing constant, linear and quadratic
log-spectral tilt. This limits sensitivity to interpolation filtering, but also
discards differences in spectral tilt and the upper half of the spectrum.

All inside feature frames participate in blocks of at least 48 frames. Blocks do
not share feature frames; their PCM analysis windows overlap. Every block needs
temporal variation, mean cosine similarity at least 0.94, and no frame distance
above 0.40. An alternative with either its start or end more than 32 ms from the
best placement withholds when it independently passes 0.94, or lies within 0.025
of the best similarity. All qualifying rate alternatives participate in this
check. Repeated inside material loses coverage even when its context could
otherwise disambiguate it. Uniqueness holds over this bounded feature/rate search,
not over all possible transformations or PCM waveforms.

Adjacent block starts must respect the duration-ratio bounds, with one local-hop
allowance, and agree with the previous block's selected rate to within 16 ms.
This allows gradual drift while rejecting large splices, reordered material and
inconsistent timing. Abrupt or larger drift may abstain.

A second pass verifies temporal detail across the entire proposed interior.
It smooths PCM with a five-sample binomial filter, then compares overlapping
32 ms windows every 16 ms, including a final window at the tail. Each window
needs DC-centered waveform correlation of at least 0.94; a good mean over a long
spectral block cannot compensate for a failed short window. Verification leaves
16 ms of filter-edge padding at each reference edge, outside the much larger
returned boundary trims. It checks across spectral-block seams without resetting
the temporal chain.

The detail pass searches within 16 ms of the coarse path, refines phase to a
quarter sample, and refines the selected block rate by up to 0.01 in steps of
0.002 within the original 0.94 to 1.06 bounds. Adjacent detail placements must
advance within those duration bounds plus two samples of phase tolerance.
Overlapping windows cover local samples between placements; a discontinuous
collection of individually similar fragments does not establish the whole
interior. This additional evidence deliberately sacrifices transformation recall
when the short-time waveform cannot be verified.

Returned half-open sample intervals trim inward: the start excludes about 152 ms
from the first placement, and the end stops at the beginning of the final analysis
window, typically about 128 ms before the annotation end. The result does not
extrapolate across unsupported edges. Trimming sacrifices marked coverage.
Approximate matches cannot prove semantic category, PCM identity or zero
editorial loss. Short substitutions, correlated replacements and changes removed
by smoothing or normalization can still escape detection. Pitch-preserving time
stretch and arbitrary codec or editing transformations are not established
capabilities.

## Cost and withholding

`Report` contains `interval`, `withheld`, `inside_blocks`, `verified_blocks`,
`matched_contexts`, `minimum_similarity` and `work`. Similarity is the minimum over
verified spectral blocks, or zero when none was verified; it is not a confidence
probability. `verified_blocks` counts spectral verification, so all blocks may be
verified while the temporal-detail pass still withholds the interval. Withholding
reasons distinguish missing inside evidence, ambiguity, inconsistent timing,
insufficient context and work exhaustion. Invalid bounds
and uninformative reference material return `Error`.

The default work budget is 20 million spectral comparisons and temporal-detail
sample pairs, including uniqueness and phase/rate searches. Exhaustion withholds
even after finding a promising candidate. There is no candidate truncation or
timestamp fallback. Feature extraction is outside that budget and analyzes the
bounded local slice for every rate. Approximate worst-case
feature-bank storage is 120 MiB; a block's candidate list can add roughly 24 MiB.
The low-pass reference adds up to 7.4 MiB, and the local waveform adds up to
36.7 MiB. Temporal verification makes long marks more likely to exhaust the
comparison budget before completion. This is an offline batch experiment, not an
incremental or low-latency playback path.

## Synthetic validation

Run `cargo test --locked --test alignment`. The seeded nonmusic-noise positives use
three seeds, gain 0.62, a 1,237-sample offset, non-grid duration ratios 0.973/1.027,
and a nonlinear clock with linearly changing instantaneous ratio up to +/-2.5%.
Both drift directions are tested. An independent integral of that clock defines
the labels. All 15 combinations resolved with 92.72% to 93.22% interval coverage
and zero editorial samples in the constructed labels. Every positive also asserts at least 90% coverage, so blanket
abstention cannot pass. Boundary trimming prevents full sponsor coverage.

Negative constructions cover whole and partial substitution, repeated recordings,
a repeated altered-speed copy, repeated inside material with distinct context,
removed or reordered inside material, unrelated noise and an out-of-range ratio
of 1.13. All nine withheld for evidence/timing reasons, not exhausted budgets.
Three additional 32 ms block-seam insertions withheld. Brief-substitution tests
replace 20 ms with independent noise or reversed source samples at four positions,
including a spectral-block seam and a late interior location, for three seeds.
Each unchanged source must also resolve, and the negative checks reject budget
exhaustion as a substitute for missing evidence. The preceding matcher admitted
the first reversed substitution with spectral similarity 0.9896. Separate tests
cover transformed intro/outro, explicit missing context, boundary-grid phases at
the minimum mark, silence, stationary tones, input bounds and exhausted budgets. Unit guards cover
same-start rate aliases with distinct endpoints, selected-rate chain consistency,
and exhaustion after a perfect candidate. These fixtures establish constructed
behavior, not podcast accuracy or a broad recall target.

The independent P4.5 expanded alignment CI checks all 27 families plus 20
independently seeded 20 ms editorial substitutions (case indices 16 through 529,
step 27; default seed 20260405). All 21 reports passed, with 46 unique cases,
zero wrong intervals and zero editorial samples. The earlier matcher admitted
seven of those substitutions, losing 140 ms. The 27-family predictions remain
unchanged, including gain, speed, drift, codec and multi-break positive controls.
See `experiments/p45-simulation.md` for construction and gate definitions.

The complete 270-case baseline replay (`--long-seconds 60`, seed 20260405)
measured 269 cases and retained the existing codec-generation error at index 93.
Wrong intervals fell from two to zero, and editorial loss fell from 40 ms to zero.
Resolved cases fell from 170 to 165: the two unsafe substitutions now abstain,
one additional speed-fast case fails detail timing, and two multi-break cases
exhaust the unchanged shared work budget. All other predictions remain unchanged.

| Supported positives | Before detail | With detail |
| --- | ---: | ---: |
| Original, alternative, complete adjacent ads, gain (each) | 10/10 | 10/10 |
| Multi-break | 10/10 | 8/10 |
| Speed slow | 10/10 | 10/10 |
| Speed fast | 10/10 | 9/10 |
| Drift | 9/10 | 9/10 |
| Codec | 9/10 | 9/10 |

Total sponsor misses increased from 390,546.25 ms to 417,292 ms. The full quality
gate remains failed: multi-break recall is below 95%, and codec generation still
leaves one case unmeasured. Source and binary stability passed. Request p95 wall
and worker CPU were 4,640 ms and 4,490 ms, versus 4,357 ms and 4,340 ms before;
worker peak RSS was 20.3 MiB versus 16.9 MiB. These host measurements still fail
the phone latency proxy. Conservative abstention reduces editorial loss without
establishing broad replacement recall or real-world safety.

Run `cargo test --locked --release --test alignment -- --ignored --nocapture` for
the bounded benchmark. An optimized run with a four-second mark measured:

| Local duration | Historical spectral-only time | With detail verification | Work units with detail |
| --- | ---: | ---: | ---: |
| 12 s | 0.764 s | 0.815 s | 6,429,557 |
| 60 s | 3.939 s | 4.258 s | 7,009,729 |
| 600 s | 40.167 s | 44.664 s | 13,494,076 |

Marking took 11.9 ms. A separate fresh-process resource run measured 166.9 MiB
peak RSS, compared with the historical 129.9 MiB; its elapsed times were slower
under host contention. Each result covered 29,762 of 32,000 marked samples
(93.01%), with zero constructed editorial samples. Timings depend on hardware.
The 60/600-second measurements still exceed the existing simulation's
2-second/30-second latency targets, and the 600-second RSS exceeds 128 MiB.
No resource threshold was relaxed.

The unchanged acoustic FFmpeg smoke regression separately passed known-inside
14/14 with zero wrong candidates or editorial milliseconds. Its broad gate still
failed at 8/12 easy cases and 24,097 missed sponsor milliseconds. That regression
does not evaluate this alignment API or meet the broad replacement-recall target.
