# File playback

`LocalPlayback` resolves caller-fetched public v1 annotations against a readable local file. It delegates decoding and matching to `soundskip::player`, returns candidates only after successful completion, and performs no networking, contribution writes or playback actions. Use app-owned networking to fetch fresh JSON and handle withdrawal/404 before calling it. Never retry an exact ambiguity with acoustic matching automatically.

## Exact matching

```swift
let playback = try LocalPlayback(options: defaultPlaybackOptions())
let result = try playback.resolveFile(
    path: localPath, episodeKey: episode,
    annotationJson: publicV1Json, observer: nil)
let intervals = result.exact.intervals
```

```kotlin
LocalPlayback(defaultPlaybackOptions()).use { playback ->
    val result = playback.resolveFile(
        checkedUtf16(localPath), checkedUtf16(episode), checkedUtf16(publicV1Json), null)
    val intervals = result.exact.intervals
}
```

Kotlin snippets use the [`checkedUtf16` helper](../examples/kotlin/Utf16.kt); [validate strings before native calls](native.md#kotlin-string-preflight) to avoid a generated UniFFI handle leak on malformed UTF-16.

`episodeKey` is always explicit and must be 64 lowercase hex bytes. The strict public v1 parser checks JSON limits, duplicate/unknown fields and algorithms. A different document key throws `EpisodeMismatch`; it is never inferred from the document. Identity helper functions preserve their existing exact UTF-8 semantics.

`markNormalizedFile(path, MarkRequest, observer)` creates public v1 PCM anchors from WAV, MP3, AAC/ADTS or M4A. The decoder mixes/resamples supported input to signed i16 mono 8000 Hz. Marks use decoded milliseconds on a 10 ms grid and need one second of context on either side. The mobile wrapper performs a second complete exact scan before returning JSON to verify reference-wide uniqueness. The caller must keep the file stable across both scans. These anchors match identical normalized samples, not arbitrary reencodings. Reencoded exact failures remain final.

`resolveFile` selects raw encoded MP3 matching only for public v1 MP3-anchor annotations. It does not guess based on the filename. Raw marking remains available through `Mp3Audio.markVerified`; that API parses supported frame envelopes, not decoded media. Its generated parser-only smoke fixtures must never be supplied to a player as playable MP3s.

## Clocks and completion

`FileExactResolution.exact.clock` distinguishes `decodedPcm8Khz` from `encodedMp3Frames`; `decode` is present only for decoded inputs. Exact interval endpoints are milliseconds with an exclusive end. The existing low-level `pcm8Khz` clock continues to describe caller-supplied PCM.

The decoded clock starts at zero and includes codec priming and padding. Acoustic endpoints are samples in the same clock; divide by 8000 for seconds. Neither clock maps codec edit lists, platform-player trim, seek behavior or output latency. Establish that mapping in the app before displaying positions on its playback timeline. Encoded MP3 frame milliseconds exclude decoder delay and padding and need a separate mapping.

`defaultPlaybackOptions()` uses the root player's budgets: 800 output samples per block, 1 GiB cumulative input reads including probing/seeks, and 24 hours of output samples. Apps should lower budgets to their expected files. `blockSamples` must be in 1...65536; byte/sample budgets must be positive. Decoder/matcher state is bounded, but container metadata parsing is not a memory sandbox. Foreign JSON strings and documents still allocate.

The default `RequireDeclaredDuration` rejects unknown-duration EOF. ADTS AAC and raw encoded MP3 require an explicit `CallerVerifiedComplete` option only after the caller independently verifies the intended complete recording. This assertion never overrides declared-duration truncation or decoder errors. A declared duration is structural evidence, not authenticity. `DecodeSummary.end` reports `DeclaredDurationReached` or `CallerVerifiedEof`; the latter records the caller assertion, not a decoder guarantee. Files must be regular, readable, stable local files, not platform content/security-scoped URI handles.

## Acoustic opt-in

Acoustic matching uses a separate local-only document, never public v1 JSON. Keep its association with the intended episode in app-owned local storage; the acoustic document has no episode identity. Do not upload local marks or fingerprints automatically.

```swift
let document = try playback.markAcousticFile(
    path: referencePath, startSample: 32019, endSample: 64043,
    includeInside: true, observer: nil)
let acoustic = try playback.resolveAcousticFile(
    path: listenerPath, documentJson: document,
    policy: defaultAcousticPolicy(), observer: nil)
```

```kotlin
val document = playback.markAcousticFile(
    checkedUtf16(referencePath), 32019uL, 64043uL, true, null)
val acoustic = playback.resolveAcousticFile(
    checkedUtf16(listenerPath), checkedUtf16(document), defaultAcousticPolicy(), null)
```

`defaultAcousticPolicy()` requires known inside content, with the root's proposed similarity threshold 0.94 and margin 0.06. These scores are local heuristic thresholds, not probabilities or validated production confidence. Mark with `includeInside = true` for conservative inside evidence. Missing inside evidence, unknown replacement or ambiguous/missing boundaries withholds the interval under this policy. An explicit `requireKnownInside = false` may expose a boundary-only proposal; `gap` stays `Unknown` and does not confirm an ad.

`FileAcousticResolution` carries the decoded clock, total samples, decode summary, before/after/optional inside match evidence, gap classification, optional interval and optional withheld reason. Evidence retains best and runner-up similarities, uniqueness and optional frame index. Match frame positions use the core analysis grid (64-sample hop); interval `uncertaintySamples` is nominal grid quantization, not a guaranteed alignment-error bound. `KnownMarkedAudio` means whole-gap spectral consistency, not byte equality or proof of unchanged content.

Exact boundaries cannot detect editorial replacement between unchanged anchors. Acoustic inside evidence reduces some such proposals but is not a semantic ad classifier. Keep automatic skipping disabled.

## Cancellation and errors

All operations are synchronous; run them off the UI thread. Supply an optional `PlaybackObserver` to receive opened-source metadata, decoded counters and exact-scan counters. Its `onProgress` runs on the calling thread and returns `true` to continue or `false` to cancel that operation. It reports no partial candidate intervals. Observers must be thread-safe, stay brief and avoid UI access or recursive matching.

`LocalPlayback.cancel()` is thread-safe, can be called from an observer or another thread, and permanently cancels that session. Create another session for new work. A callback returning `false` cancels only the current operation. Cancellation is checked between decoder blocks, raw MP3 reads and progress events, including final exact progress. It cannot interrupt a blocked file read, container probing or one matcher operation. No async runtime or foreign coroutine cancellation is installed automatically. An app-owned task must call `cancel()` explicitly. Keep the native handle alive until that task exits; Kotlin `use` must enclose the entire task lifetime.

Errors preserve existing exact typed failures and add `Cancelled`, `UnverifiedCompletion` and `InvalidAcoustic`. Media failures map to `InvalidAudio`, media/file I/O failures to `Io`, and malformed keys/budgets to `InvalidInput`. Some truncated containers report an I/O EOF rather than a decoder error; both withhold all results. Acoustic mismatch is normally a successful result with a withheld reason rather than an exception. Handle `interval == nil`/`null` before using endpoints.

The [Swift](../examples/swift/Smoke.swift) and [Kotlin](../examples/kotlin/Smoke.kt) consumers exercise identical normalized-file workflows, explicit completeness, conservative and boundary-only policies, unknown inside content, AAC/M4A reencoding, raw MP3 clock separation, limits and progressive cancellation. They generate all nonmusic audio locally using Python and FFmpeg; no recordings or protected music are fetched.
