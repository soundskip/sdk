# Benchmark inputs and measurements

## Authorized pairs and truth

`benchmark.py run` accepts `suite.json` with schema version 1. The suite directory
contains the paired files; absolute paths, escaping symlinks, traversal outside
the directory, URL syntax, nonregular files, and hash mismatches fail validation.
Declared target duration must equal the actual local clock (floored to integer
milliseconds); reference marks must leave the required WAV/MP3 anchor context.
The local duration reader checks normalized WAV or homogeneous MPEG-1 Layer III
frame envelopes, not compressed payload integrity. Native parsing remains the
matching authority. File hashes identify bytes and do not prove permission. The operator must supply
only authorized nonmusic files; do not use private media. This tool neither
collects recordings nor verifies the operator's rights attestation.

For real local pairs, use this structure with actual paths, hashes, and manually
reviewed labels. The example is a template and does not identify supplied media:

```json
{
  "schemaVersion": 1,
  "episodeKey": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "authorization": {"kind": "authorized-local", "attested": true},
  "cases": [{
    "id": "operator-selected-id",
    "format": "wav",
    "clock": "decoded-pcm-ms",
    "reference": {"path": "reference.wav", "sha256": "REPLACE_WITH_FILE_SHA256"},
    "local": {"path": "local.wav", "sha256": "REPLACE_WITH_FILE_SHA256"},
    "marks": [{"startMs": 6000, "endMs": 9000}],
    "truth": {
      "durationMs": 15000,
      "sponsor": [[6000, 9000]],
      "editorial": [[0, 6000], [9000, 15000]],
      "emptyBreaks": []
    },
    "provenance": {
      "kind": "human-manual",
      "labeler": "operator-selected-reviewer-id",
      "method": "Describe independent review and boundary uncertainty here"
    }
  }]
}
```

Intervals are half-open integer milliseconds, sorted and disjoint within each
list, with at most 1024 entries per list. Sponsor and editorial intervals must partition the entire local duration;
a missing label is not an editorial label. `emptyBreaks` holds local boundary
points where a known insertion opportunity has no sponsor audio. Reference
`marks` supply source annotations, not target truth. Workers receive paired file
references and marks only, never target labels. Reports contain opaque case IDs,
file hashes, byte counts and provenance; labeler IDs and free text can still be
sensitive. Keep reports local and review them before sharing.

WAVs must already be mono signed 16-bit 8 kHz PCM. MP3 cases use `format: "mp3"`,
`clock: "mp3-encoded-frame-ms"`, and marks such as
`{"startFrame": 230, "endFrame": 345}`. The encoded frame clock includes delay
and padding: `floor(index * 1152 * 1000 / sampleRate)`. Do not compare these
labels with player or decoded timestamps. Independent encodes are different raw
frames. The MP3 fixture splices are reservoir-free to avoid compressed-frame
dependencies; this does not validate arbitrary real-world MP3 splices.

The generated suite instead uses authorization `generated-nonmusic` and label
provenance `synthetic-design`. [truth-design.json](truth-design.json) contains
hand-specified WAV intervals; MP3 truth uses the explicit frame edit recipe in
[fixtures.py](fixtures.py). These are construction labels, not listening labels.
The noise generator makes amplitude-modulated random noise, raw-frame splices,
and local MP3 encode/decode transformations. It never generates speech or music.
A separate authorized speech extension uses authorization
`authorized-derived-speech` and provenance `controlled-splice`, keeping its
constructed labels distinct from both noise fixtures and future human-manual
real paired-rendition truth. See [controlled speech results](results-speech.md).

## Measurements

Each case/repeat runs in a fresh Python worker. Repeats are separate observations,
not independent examples; report totals count repeats. File permission/hash
validation and fixture encoding occur outside measured matcher stages. Wall
times use `perf_counter` and include file reads within each named stage.

- Acoustic rows report reference/local fingerprint extraction, anchor slicing,
  search time, feature counts, and logical float64 byte counts. Python object
  overhead is excluded from logical sizes and included in process RSS.
- Native `markMs` includes parsing, anchor hashing, whole-reference uniqueness
  checking and CLI startup. `resolveMs` includes local indexing, search and CLI
  startup. The CLI exposes no independent hash-only timer: these are end-to-end
  costs, not isolated SHA-256 speed measurements. `anchorDigestBytes` counts
  SHA-256 payloads; `annotationBytes` counts serialized annotation JSON.
- `workerPeakRssBytes` is the worker process high-water RSS.
  `nativeChildPeakRssBytes` is the largest child high-water RSS across native mark
  and resolve commands in that worker, not their sum. Linux/BSD values are
  converted from KiB; macOS values are bytes. These Unix `getrusage` measurements
  include interpreter/process-launch overhead and may retain fork-inherited
  high-water memory. They are not algorithm-only allocations or a whole-tree
  simultaneous peak. Windows is unsupported.
- `isolatedWallMs` includes Python worker startup. Native binary SHA-256,
  interpreter/platform, paired hashes, and acoustic thresholds identify a run.
  Timings depend on hardware, build profile, filesystem cache and background
  load; there is no cache flushing or real-time guarantee.

A wrong skip is one predicted interval with any editorial overlap.
`editorialLossMs` sums the editorial duration covered by predictions.
`sponsorHitMs` and `sponsorMissMs` measure sponsor coverage and uncovered sponsor
duration, including abstentions. Boundary errors are signed predicted-minus-truth
start/end errors. An order-preserving one-to-one assignment first maximizes the
number of positive-overlap pairs, then their total overlap. Dynamic programming
avoids a greedy early match taking a later interval's only prediction. Unmatched
truth and predictions are reported separately. One merged prediction cannot earn
boundary matches for several truth intervals. Coverage still measures every overlap.
Do not summarize boundary errors without the unmatched counts.

An abstention means no skip because a required anchor was missing, ambiguous,
weak or unordered. Native success with an empty break is `resolved` with no
intervals. The acoustic prototype conservatively abstains on zero-length gaps.
Unsupported formats and reference-marking/unexpected native failures are separate
from abstentions and excluded from accuracy metrics. `emptyBreakWrongSkips`
counts labeled empty points inside a prediction. A wrong episode or invalid
annotation is a strict rejection, never permission to invoke a fallback.

## Acoustic prototype

[acoustic.py](acoustic.py) indexes log RMS energy in nonoverlapping 20 ms windows.
It searches for each one-second reference envelope using mean-centered normalized
correlation. A match needs correlation at least 0.96 and a margin of at least
0.08 over candidates more than 500 ms away. Constant/quiet anchors, duplicate
locations, reversed/overlapping boundaries, and missing context abstain.
Thresholds were chosen for the synthetic fixture and have no calibrated
probabilistic meaning. This search is linear per anchor and keeps WAV samples
and features in memory; the prototype limits input to one hour.

The acoustic backend is an explicit experiment, never an automatic retry after a
native rejection. It accepts normalized WAV only and emits local diagnostics,
not public-wire fingerprints or playback instructions. The codec tests really
encode generated nonmusic noise with MP3 and decode it before searching. Strong
random amplitude variation makes this fixture easier than conversational speech.
[The controlled speech extension](results-speech.md) provides a separate tiny
natural-speech test. Neither experiment establishes behavior under loudness
compression, resampling drift, background sound, time stretching, real podcasts,
or other encoders/bitrates.

Both exact and acoustic anchors can match around an editorial insertion inside
the proposed skip. The fixture deliberately records this failure: unchanged
boundaries do not establish that the whole gap is advertising. The prototype
must not be promoted to automatic playback skipping without authorized paired
recordings, independent manual truth, adversarial negative cases, and a reviewed
editorial-loss budget. Provider assertions from [providers.py](providers.py)
cannot replace that truth.
