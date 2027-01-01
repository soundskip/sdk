# Soundskip mobile

Swift and Kotlin bindings for local podcast annotation matching from WAV, MP3, AAC and M4A files.

The standalone Rust crate uses UniFFI 0.33.0. Audio stays on the device; calls return candidate intervals, never playback commands. Exact anchors cannot distinguish an ad from editorial content substituted between unchanged anchors. Keep automatic skipping disabled.

## Try it

Install stable Rust (edition 2024), Python 3, FFmpeg with AAC and libmp3lame encoders, Kotlin 2.1+ and JDK 17+. Supply [JNA 5.17.0](https://repo.maven.apache.org/maven2/net/java/dev/jna/jna/5.17.0/); generated Kotlin uses JNA, including on Android.

From the SDK checkout:

```sh
cargo test --locked --manifest-path bindings/mobile/Cargo.toml
JNA_JAR=/absolute/path/jna-5.17.0.jar bindings/mobile/scripts/smoke-kotlin.sh
```

Expected final output: `Kotlin/JNA smoke passed`. The test generates nonmusic noise, local FFmpeg encodings and parser-only MPEG envelopes under ignored `build/`. It needs no recordings or accounts. The library itself never invokes FFmpeg.

On macOS with Swift 6 and Xcode command-line tools:

```sh
bindings/mobile/scripts/smoke-swift.sh
```

Expected final output: `Swift smoke passed`. Both language consumers pass on Linux ARM64, including decoded file matching and acoustic opt-in. iOS and Android packaging still require hosted validation.

## Usage

After [generating and linking](docs/native.md), Swift calls use typed records and throwing methods:

```swift
let podcast = try podcastKey(kind: .guid, identifier: publisherGuid)
let episode = try episodeKey(podcastKey: podcast, guid: itemGuid)
let playback = try LocalPlayback(options: defaultPlaybackOptions())
let candidates = try playback.resolveFile(
    path: authorizedLocalFile, episodeKey: episode,
    annotationJson: callerFetchedV1Json, observer: nil)
```

Kotlin owns native handles with `use` and catches `MobileException` variants:

```kotlin
import org.soundskip.mobile.*

LocalPlayback(defaultPlaybackOptions()).use { playback ->
    val candidates = playback.resolveFile(
        checkedUtf16(authorizedLocalFile), checkedUtf16(episodeKey),
        checkedUtf16(callerFetchedV1Json), null)
}
```

Copy [`checkedUtf16`](examples/kotlin/Utf16.kt) into Kotlin app code to [preflight strings before native calls](docs/native.md#kotlin-string-preflight).

The caller fetches public v1 JSON; mobile code performs no networking. [File playback](docs/playback.md) covers normalization, explicit clocks, completeness, cancellation and local-only acoustic policy. Existing `PcmAudio`, `Mp3Audio` and `Annotation` APIs remain available.

Run synchronous matching off the UI thread. Identity preserves exact UTF-8 without trimming or normalization; feed identifiers must be original public URLs, never tokenized/private URLs. [Native contracts and packaging](docs/native.md) cover clocks, errors, MP3 boundaries, iOS XCFrameworks and Android ABI outputs. Complete runnable examples live in [`examples/swift/Smoke.swift`](examples/swift/Smoke.swift) and [`examples/kotlin/Smoke.kt`](examples/kotlin/Smoke.kt).
