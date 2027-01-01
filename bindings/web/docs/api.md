# API contract

Import `createSoundskip` and `SoundskipError` from the generated
`pkg/browser/index.js`. TypeScript declarations live beside it. The generated
`wasm/` modules are implementation details: their string returns and thrown
JSON strings are not the public API.

## Initialization and memory

`createSoundskip(bytesOrModule): Soundskip` initializes synchronously from
BufferSource or WebAssembly.Module. It rejects URLs and strings rather than
fetching them. Loading application code remains the caller's responsibility.

Facades share one wasm-bindgen instance per imported module; later initialization
does not replace it. Use separate Workers for isolated instances. Calls copy
inputs into Wasm and leave the supplied arrays unchanged. Results are ordinary JS
objects. Streaming matchers own Wasm state: call `finish` or `cancel` to release it.
Keep input buffers stable during calls. Arrays must belong to the current JS realm.
Each call runs synchronously; use a Worker to avoid blocking the UI.
Memory includes both JS inputs and Wasm copies, and the Wasm allocator may retain
its high-water mark. Exhaustion or a Wasm trap can throw a native runtime error.

## Identity

`podcastKey(kind: "guid" | "feed", identifier: string): string` and
`episodeKey(podcastKey: string, guid: string): string` delegate to the SDK's
domain-separated SHA-256 v1 identity functions. Values use exact UTF-8 with no
trimming, URL rewriting, or Unicode normalization. Identity text must be
nonempty, NUL-free, and at most 4096 UTF-8 bytes. Keys contain 64 lowercase hex
characters. Lone UTF-16 surrogates are rejected before encoding.

Prefer publisher podcast GUIDs; otherwise use the original public feed URL.
Callers must exclude private or token-bearing identifiers from data they later
disclose. The binding never discovers feeds, infers GUIDs, or posts annotations.

`renditionId(bytes: Uint8Array): string` hashes every supplied byte, including
metadata, without decoding. It is optional local information and is unnecessary
for public annotation lookup. Unlike the native path-based API, it uses no files.

## Manifests

`validateManifest(manifestJson: string): Manifest` validates original JSON and
returns a v1 object. Resolve methods also accept original JSON text, preserving
the SDK's rejection of duplicate fields. Unknown fields, unsupported versions
or algorithms, bad digests, invalid times, oversized documents, and mixed
algorithms fail validation. The SDK limits JSON to 1 MiB and 1024 segments.

Returned mark objects use the unchanged wire contract:
`{ version: 1, episodeKey, segments }`, with sponsor segments containing
`startMs`, `endMs`, `algorithm`, `before`, and `after`.
The PCM algorithm retains its wire name `pcm8k-sha256-v0` inside a v1 manifest.

## PCM

`markPcm(samples, episodeKey, startMs, endMs): Manifest` accepts signed i16
mono samples already normalized to 8000 Hz in an Int16Array. The half-open
interval requires one second of samples on either side and
`1000 <= startMs < endMs <= 86400000`, on the 10 ms grid.

`resolvePcm(samples, episodeKey, manifestJson): Resolution<"pcm-8000hz">`
scans the entire supplied listener rendition on that grid. Marks also resolve
against their reference rendition before returning, rejecting ambiguous anchors.

## MP3

`markMp3Frames(bytes, episodeKey, startFrame, endFrame): Manifest` accepts a
Uint8Array and a half-open frame interval. It requires eight adjacent frames on
each side. `markMp3(bytes, episodeKey, startMs, endMs)` instead accepts integer
milliseconds that exactly name encoded frame boundaries. Prefer frame indices
when available.

`resolveMp3(bytes, episodeKey, manifestJson): Resolution<"mpeg1-layer3-frames">`
uses raw MPEG-1 Layer III frames without decoding. The core rejects unsupported,
truncated, oversized, and malformed streams, changing sample rates, and
Xing/Info/VBRI seek headers. Supported ID3 metadata does not participate in anchors.
MP3 input is limited by the SDK to 512 MiB and 24 hours.

Frame milliseconds are `floor(frameIndex * 1152 * 1000 / sampleRate)`.
They are encoded-frame times, not a browser player's decoded playback clock:
encoder delay, padding, and player behavior can differ. This binding supplies
no implicit mapping to HTMLMediaElement.currentTime.

## Streaming exact matching

`createPcmMatcher(episodeKey, manifestJson, expectedInputBytes?)` and
`createMp3Matcher(episodeKey, manifestJson, expectedInputBytes?)` create bounded
incremental v1 matchers. PCM `push` accepts Int16Array samples; MP3 `push` accepts
Uint8Array bytes. Arbitrary chunk sizes, subarrays, and empty chunks are valid.
MP3 chunks can split metadata, headers, or frame payloads. PCM chunks can split
exact-anchor windows and the 10 ms search grid, but contain whole i16 samples.

```ts
const matcher = soundskip.createPcmMatcher(episode, manifestJson, decodedSampleCount * 2);
try {
  for await (const samples of normalizedPcmChunks) {
    const progress = matcher.push(samples);
    // progress.clock === "pcm-8000hz"; no candidates or intervals yet
  }
  // The application must verify transport and decoder completion first.
  const result = matcher.finish("complete");
} finally {
  matcher.cancel();
}
```

`push` returns `{ clock, inputBytes, audioUnits, windowsHashed, bufferedAudioBytes }`.
`audioUnits` counts decoded samples for PCM and encoded frames for MP3.
`bufferedAudioBytes` counts retained audio payload, excluding caller-owned input,
Wasm input copies, and manifest/match state. PCM retains 16000 audio bytes; MP3
retains at most nine 1441-byte frames plus 128 tail bytes. Neither retains the
entire rendition. Bounds and validation otherwise match the SDK's streaming core.

`finish("complete")` consumes the matcher and resolves only after the entire
listener scan. Its result has the same shape, clock, and evidence as the batch
resolver. A later repeated anchor invalidates an earlier apparent match.
`finish("incomplete")` always throws `INVALID_AUDIO` without producing a result.
Completion is mandatory; omitting it or supplying another value fails. Every
finish attempt closes the matcher, including validation or match errors.

`cancel()` idempotently releases state without a result. Any push error also
closes the public matcher. Further push or finish calls throw `INVALID_STATE`.
Cancel in a `finally` block when a transport, decoder, or application can fail.

The optional expected count checks raw MP3 bytes including metadata, or decoded
PCM bytes (`samples * 2`, always even). It is a nonnegative safe integer subject
to the audio limits. Overrun fails during push; underrun fails during finish.
Use independently verified lengths when available. Even with expected length,
only the caller can attest complete transport/container EOF: a missing suffix
ending at a legal sample or frame boundary cannot be detected from audio alone.

## Local acoustic PCM

`markAcousticPcm(samples, startSample, endSample, includeInside = true)` returns
an opaque local `AcousticDocument`. `resolveAcousticPcm(samples, documentJson,
policy?)` scans a complete normalized listener and returns `AcousticResolution`.
Both accept signed i16 mono 8000 Hz PCM. They perform no decoding or resampling.
These are explicit opt-in calls, separate from v1. An acoustic document cannot
enter `validateManifest`, and an acoustic result has no v1 version or episode key.
The binding never retries a failed exact match through acoustic matching.

```ts
const document = soundskip.markAcousticPcm(referencePcm, 32019, 64043);
const result = soundskip.resolveAcousticPcm(listenerPcm, JSON.stringify(document));
// result.clock === "decoded-mono-pcm-8000hz"
// result.evidence === "local-spectral-anchors"
// result.interval is null when the default inside-content check fails
```

Mark boundaries, interval `startSample`/`endSample`, and `totalSamples` use the
decoded sample clock, not milliseconds or encoded MP3 frames. Mark positions
must be unsigned 32-bit integers. The half-open mark needs about 2056 ms of
outside context on each side. Inside evidence covers approximately 312 ms
through 120 seconds; uninformative or silent anchors fail marking.

The default policy uses `minSimilarity: 0.94`, `minMargin: 0.06`, and
`requireKnownInside: true`. Thresholds are decision rules, not probabilities.
Similarity must lie in `[0.8, 1.0]`, margin in `[0.01, 0.2]`, both finite.
Explicit `requireKnownInside: false` permits boundary-only proposals with unknown
contents. Marks made with `includeInside: false` are withheld by the default.

Results report separate `before`, `after`, and nullable `inside` evidence:
`{ bestSimilarity, runnerUpSimilarity, unique, frame }`. `frame` is a 64-sample
hop index or null when not unique. Scores below the pruning floor may remain
unmeasured (`bestSimilarity: -1`); runner-up scores can be conservative floors.
Both outside matches and the inside match, when required, must be unique across
the full listener. Whole or localized replacement can withhold an otherwise
plausible interval.

`gap` is `known-marked-audio`, `unknown`, or `removed`. `withheld` is
`missing-or-ambiguous-boundary`, `boundary-order`, `unknown-gap`, or null.
Removed gaps have no interval. A returned interval includes
`uncertaintySamples: 64`: nominal grid quantization, not a guaranteed alignment
error bound. Known marked audio means spectral consistency, not exact identity
or proof of unchanged editorial content. Real podcast accuracy remains
unmeasured; spectral-preserving edits and short edge edits can pass. See the
[SDK acoustic contract](../../../docs/acoustic.md) for algorithm limits.

## Resolution and safety

Exact results add local binding fields to the SDK resolution, without changing a
manifest: `{ version: 1, episodeKey, segments, clock, evidence }`.
Evidence is the literal `exact-boundary-anchors`. Segment boundaries are
half-open and use the explicit clock. Results are sorted; zero-length gaps are
omitted. Any missing or globally repeated anchor, reversed boundary, overlapping
result, episode mismatch, or algorithm mismatch fails the whole operation.

The caller must supply the complete listener rendition: a prefix cannot establish
whole-rendition uniqueness. There is no retry with approximate matching or
reference-time fallback. Matching anchors identify an intervening gap, not its
contents. Editorial changes or an unknown replacement between unchanged anchors
are indistinguishable from an ad insertion. A candidate is not permission to skip.

## Errors

Validation and match failures throw SoundskipError, whose `code` is one of:
`INVALID_ARGUMENT`, `INVALID_IDENTITY`, `INVALID_MANIFEST`, `INVALID_AUDIO`,
`EPISODE_MISMATCH`, `MISSING_ANCHOR`, `AMBIGUOUS_ANCHOR`, `ANCHOR_ORDER`,
`OVERLAPPING_SEGMENTS`, `INVALID_ACOUSTIC_DATA`, `INVALID_STATE`, or `INTERNAL`.
Treat messages as diagnostics rather than stable machine-readable values. Initialization of invalid Wasm and resource
exhaustion can throw native errors.

All numeric positions must be finite unsigned 32-bit integers; expected stream
lengths instead accept nonnegative safe integers. Both the JS facade and the Rust
boundary prevent wrong input types or numeric truncation from silently changing
intervals. Audio-specific limits and grid alignment apply afterward.
