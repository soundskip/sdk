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
inputs into Wasm, leave the supplied arrays unchanged, and return ordinary JS
objects with no handles to free. Keep input buffers stable during calls.
Arrays must belong to the current JS realm. Matching scans the complete supplied
listener rendition synchronously; use a Worker to avoid blocking the UI.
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

## Resolution and safety

Results add local binding fields to the SDK resolution, without changing a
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
`OVERLAPPING_SEGMENTS`, or `INTERNAL`. Treat messages as diagnostics rather
than stable machine-readable values. Initialization of invalid Wasm and resource
exhaustion can throw native errors.

All numeric positions must be finite unsigned 32-bit integers. Both the JS facade
and the Rust boundary prevent wrong input types or numeric truncation from silently
changing intervals. Audio-specific limits and grid alignment apply afterward.
