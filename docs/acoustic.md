# Local acoustic matching

`soundskip::acoustic` proposes decoded-audio intervals using local spectral fingerprints. It accepts mono signed i16 PCM at 8000 Hz, requires no provider integration, and performs no I/O. Its documents and cache chunks are local formats; they are not Soundskip v1 data. Callers must opt in. No result authorizes automatic skipping or contribution submission.

## Usage

For a small recording already in memory:

```rust
use soundskip::acoustic::{self, FingerprintIndex, Fingerprinter, Policy, Scanner};

fn propose(source: &[i16], listener: &[i16]) -> Result<acoustic::Resolution, acoustic::Error> {
    let index = FingerprintIndex::from_samples(source)?;
    let document = acoustic::mark(&index, 32_019, 64_043, true)?;
    let mut scanner = Scanner::new(document, Policy::default())?;
    let mut fingerprinter = Fingerprinter::new();
    for block in listener.chunks(8192) {
        scanner.push(&fingerprinter.push(block)?)?;
    }
    scanner.push(&fingerprinter.finish())?;
    scanner.finish()
}
```

`Resolution.clock` is `Clock::DecodedMonoPcm8000Hz`. Interval endpoints, source mark arguments, and total duration use this decoded sample clock. They are independent of MP3 frame timestamps. `uncertainty_samples` is the nominal 64-sample grid quantization (8 ms), not a guaranteed error bound for approximate matching.

A source mark needs disjoint preceding and following context, each spanning 2056 ms. Boundaries may fall between grid points. The `true` argument records optional whole-gap fingerprints. Such evidence needs 32 through 15000 complete frames, approximately 312 ms through 120 seconds. Longer marks can omit inside evidence. Silent frames or temporally uninformative anchors cause marking to fail; choose other boundaries rather than weakening thresholds.

## Streaming and local caches

`Fingerprinter::push` accepts up to 262144 samples per call. It retains one analysis window and returns bounded `FingerprintChunk` objects. `finish` returns the terminal chunk with the exact total sample count, including the unanalyzed tail. Every chunk serializes `clock: "decoded-mono-pcm-8000hz"`. Accessors `first_frame()`, `frame_count()`, `clock()`, and `total_samples()` expose cache metadata; `total_samples() == Some(count)` identifies completion, while intermediate chunks return `None`. Persist individual chunks with `to_json`; restore them with `FingerprintChunk::from_json`. Direct Serde `Deserialize` also validates algorithm, clock, feature values, size, and terminal consistency. Feed every restored chunk in order, including the terminal chunk. Chunk boundaries do not affect extraction.

`Scanner` incrementally consumes these chunks and retains only anchor-sized feature rings plus bounded candidate lists. `Marker::new(start_sample, end_sample, include_inside)` consumes the same complete chunk stream and captures only the requested outside/inside features. `Marker::finish` returns an `AnchorDocument`. Specify the requested mark before scanning, or replay a persisted local cache. `FingerprintIndex` is an optional in-memory convenience that retains the full feature sequence and therefore grows with recording length.

Chunk and document parsers reject unsupported algorithms, unknown and duplicate fields, malformed feature values, oversized inputs, inconsistent offsets, and invalid terminal counts. Chunks must be contiguous, beginning at frame zero. Any `Scanner::push` or `Marker::push` error poisons that instance. Neither can finish successfully without a complete terminal chunk. A later listener repetition can invalidate an earlier apparent match, so no pre-EOF interval is accepted.

JSON validation checks structure, not authenticity. Decode PCM locally, and bind persisted feature chunks to the correct local source using the cache layer's integrity and identity checks. A malicious cache can fabricate fingerprints. Remote timestamps, identifiers, claimed confidence, or cache metadata must never substitute for audio-derived evidence.

## Evidence and policy

The default `Policy` uses minimum cosine similarity 0.94 and minimum winner margin 0.06. These thresholds are local decision rules, not probabilities or measured false-positive rates. Configuration rejects nonfinite values and limits similarity to 0.8 through 1.0 and margin to 0.01 through 0.2.

Each outside anchor must match uniquely across the entire listener. Alternate locations more than 32 ms away compete with the winner. Candidate storage is capped at 4096 per anchor; exceeding that cap forces abstention. Scores below the pruning floor need not be computed in full. Consequently, `runner_up_similarity` can report the conservative floor rather than a measured runner-up, and `best_similarity == -1` can mean no candidate survived pruning.

`Resolution` includes separate before/after/inside `MatchEvidence`, a gap classification, an optional interval, and a withholding reason:

| Gap evidence | Meaning | Default interval |
| --- | --- | --- |
| `KnownMarkedAudio` | Whole-inside spectral match at the expected location and marked duration, within one hop | Proposal only |
| `Unknown` | Missing, mismatching, or ambiguous inside evidence; replacement or changed duration | Withheld |
| `Removed` | Outside boundaries meet within one hop, including rounding to a tiny negative gap | None |

`KnownMarkedAudio` means acoustic consistency with the mark. It does not establish byte equality or prove that no edit occurred. Inside matching checks every 32-frame block against the pruning floor as well as the whole sequence against the minimum similarity, so a localized replacement cannot hide solely in a whole-gap average. The independent inside match must also be unique.

`Withheld::MissingOrAmbiguousBoundary` rejects absent or competing outside anchors. `BoundaryOrder` rejects reversed bounds. `UnknownGap` withholds content that lacks adequate inside evidence. The caller may explicitly set `require_known_inside: false` to obtain a boundary-only proposal, which still reports `gap: Unknown`. Exact matcher ambiguity must remain final; do not silently retry an ambiguous exact result with this engine.

## Algorithm and resource bounds

The extractor uses a native radix-2 FFT with 512-sample Hann windows and a 64-sample hop. Sixteen log-power bands cover roughly 94 through 3344 Hz. Per-window mean subtraction in sample and log-spectrum space removes DC and uniform gain. Quantized, normalized spectral vectors retain more content information than a loudness envelope.

Each outside anchor has 250 frames. At most 15000 inside frames are retained. A scanner holds the document, working anchor copies, feature rings, and capped candidate arrays; memory does not grow with listener duration. Feature payload is 16 bytes per frame, about 7.2 MB per hour before serialization overhead. JSON caches are larger. The two-hour cache test checks fixed ring/candidate/mark-storage bounds while consuming approximately 900000 frames. The in-memory index is explicitly excluded from that bound.

Scan cost is linear in listener duration for a fixed document. Its worst case is O(listener frames * total anchor frames); long inside evidence costs more CPU. Conservative similarity bounds reject bad alignments early. Local inside-block checks and a silence bound reduce work further. Persistent features avoid decoding and FFT work, but do not eliminate alignment work. No duration limit applies to the streaming listener.

## Controlled validation

Run the deterministic tests with:

```sh
cargo test --locked --test acoustic -- --nocapture
cargo test --locked acoustic::tests
```

The integration fixture is generated nonmusic filtered noise, not podcast material. Tests cover gain 0.45; off-grid shifts of 1, 31, 63, and 1237 samples; unrelated input; duplicated listener content; whole and 160 ms inside replacements; removed and off-grid removed gaps; chunk-size independence; and strict local serialization and failure behavior.

When FFmpeg is available, the same test encodes a local twelve-second mono 8 kHz fixture to MP3 with libmp3lame at 24 kbit/s and AAC at 32 kbit/s, decodes it, and resolves it. It also combines each decoded codec with gain 0.6 and a 37-sample prefix shift. FFmpeg absence prints an explicit skip message for that test. Test audio and compressed files exist only in temporary directories.

On the controlled fixture, MP3 boundary/inside mean similarities are approximately 0.979 through 0.980, and AAC similarities approximately 0.993 through 0.994. Both unshifted codec tests recover the marked interval 32019 through 64043 samples exactly. These measurements establish behavior only for those generated fixtures and encoder settings.

## Limitations

Real podcast accuracy and false-positive rates remain unmeasured. This engine has no time-stretch or clock-drift model. Quiet input, steady tones, silence within an anchor, aggressive codecs, equalization, clipping, and editorial changes can force abstention. A recording with repeated content can remain unresolved even when one pair of anchors has plausible timestamps.

Spectral quantization loses detail. Short, spectral-preserving, or edge edits may pass inside consistency checks; up to 63 samples at each inside edge are outside its complete analysis windows. Scores and grid resolution cannot certify exact identity. A match can share audio while differing in editorial role. Without adequate inside evidence, the editorial-between-anchors blind spot remains; the default policy withholds the interval.
