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

`Document` retains local spectral features, not PCM or protocol JSON. Marks need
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

Returned half-open sample intervals trim inward: the start excludes about 152 ms
from the first placement, and the end stops at the beginning of the final analysis
window, typically about 128 ms before the annotation end. The result does not
extrapolate across unsupported edges. Trimming sacrifices marked coverage.
Approximate spectral matches cannot prove semantic category, PCM identity or zero
editorial loss. Short substitutions, feature collisions, and alterations outside
the retained frequency bands can escape detection. Pitch-preserving time stretch
and arbitrary codec or editing transformations are not established capabilities.

## Cost and withholding

`Report` contains `interval`, `withheld`, `inside_blocks`, `verified_blocks`,
`matched_contexts`, `minimum_similarity` and `work`. Similarity is the minimum over
verified blocks, or zero when none was verified; it is not a confidence
probability. Withholding reasons distinguish missing inside evidence, ambiguity,
inconsistent timing, insufficient context and work exhaustion. Invalid bounds
and uninformative reference material return `Error`.

The default work budget is 20 million feature comparisons, including uniqueness
searches. Exhaustion withholds even after finding a promising candidate. There is
no candidate truncation or timestamp fallback. Feature extraction is outside that
budget and analyzes the bounded local slice for every rate. Approximate worst-case
feature-bank storage is 120 MiB; a block's candidate list can add roughly 24 MiB.
Long marks can exhaust the comparison budget before completion. This is an offline
batch experiment, not an incremental or low-latency playback path.

## Synthetic validation

Run `cargo test --locked --test alignment`. The seeded nonmusic-noise positives use
three seeds, gain 0.62, a 1,237-sample offset, non-grid duration ratios 0.973/1.027,
and a nonlinear clock with linearly changing instantaneous ratio up to +/-2.5%.
Both drift directions are tested. An independent integral of that clock defines
the labels. All 15 combinations resolved with 92.72% to 93.22% interval coverage
and zero editorial samples in the
constructed labels. Every positive also asserts at least 90% coverage, so blanket
abstention cannot pass. Boundary trimming prevents full sponsor coverage.

Negative constructions cover whole and partial substitution, repeated recordings,
a repeated altered-speed copy, repeated inside material with distinct context,
removed or reordered inside material, unrelated noise and an out-of-range ratio
of 1.13. All nine withheld for evidence/timing reasons, not exhausted budgets.
Three additional 32 ms block-seam insertions withheld; two reached the timing
rejection after all inside blocks matched. Separate tests cover transformed
intro/outro, explicit missing context, boundary-grid phases at the minimum mark,
silence, stationary tones, input bounds and exhausted budgets. Unit guards cover
same-start rate aliases with distinct endpoints, selected-rate chain consistency,
and exhaustion after a perfect candidate. These fixtures establish constructed
behavior, not podcast accuracy or a broad recall target.

Run `cargo test --locked --release --test alignment -- --ignored --nocapture` for
the bounded benchmark. A measured optimized run for a four-second mark used:

| Local duration | Alignment, including feature extraction | Comparisons |
| --- | ---: | ---: |
| 12 s | 0.764 s | 137,973 |
| 60 s | 3.939 s | 718,145 |
| 600 s | 40.167 s | 7,202,492 |

Marking took 11.3 ms; process peak RSS was 129.9 MiB over that benchmark. Each result
covered 29,762 of 32,000 marked samples (93.01%), with zero constructed editorial
samples. Timings depend on hardware. The 60/600-second measurements exceed the
existing simulation's 2-second/30-second latency targets; no threshold was relaxed
to call them a pass.

The unchanged acoustic FFmpeg smoke regression separately passed known-inside
14/14 with zero wrong candidates or editorial milliseconds. Its broad gate still
failed at 8/12 easy cases and 24,097 missed sponsor milliseconds. That regression
does not evaluate this alignment API or meet the broad replacement-recall target.
