# Soundskip mobile

Swift and Kotlin bindings for local v1 episode identity and exact PCM/MP3 annotation matching.

The standalone Rust crate uses UniFFI 0.33.0. Audio stays on the device; calls return candidate intervals, never playback commands. Exact anchors cannot distinguish an ad from editorial content substituted between unchanged anchors. Keep automatic skipping disabled.

## Try it

Install stable Rust (edition 2024), Python 3, Kotlin 2.1+ and JDK 17+. Supply [JNA 5.17.0](https://repo.maven.apache.org/maven2/net/java/dev/jna/jna/5.17.0/); generated Kotlin uses JNA, including on Android.

From the SDK checkout:

```sh
cargo test --locked --manifest-path bindings/mobile/Cargo.toml
JNA_JAR=/absolute/path/jna-5.17.0.jar bindings/mobile/scripts/smoke-kotlin.sh
```

Expected final output: `Kotlin/JNA smoke passed`. The smoke test generates nonmusic noise and synthetic MPEG frame envelopes under ignored `build/`; it needs no recordings or accounts. Those MPEG envelopes test parsing and matching, not audio decoding.

On macOS with Swift 6 and Xcode command-line tools:

```sh
bindings/mobile/scripts/smoke-swift.sh
```

Expected final output: `Swift smoke passed`. Swift generation passes locally; Swift runtime and mobile target packaging require hosted validation. Linux Kotlin/JNA runtime passes locally.

## Usage

After [generating and linking](docs/native.md), Swift calls use typed records and throwing methods:

```swift
let podcast = try podcastKey(kind: .guid, identifier: publisherGuid)
let episode = try episodeKey(podcastKey: podcast, guid: itemGuid)
let audio = try PcmAudio.fromWav(path: authorizedLocalWav)
let annotation = try audio.markVerified(request: MarkRequest(
    episodeKey: episode, startMs: 1500, endMs: 2500))
let candidates = try audio.resolve(episodeKey: episode, annotation: annotation)
```

Kotlin owns native handles with `use` and catches `MobileException` variants:

```kotlin
import org.soundskip.mobile.*
import org.soundskip.mobile.Annotation

PcmAudio.fromWav(authorizedLocalWav).use { audio ->
    audio.markVerified(MarkRequest(episodeKey, 1500u, 2500u)).use { annotation ->
        val candidates = audio.resolve(episodeKey, annotation)
        val wireJson = annotation.toJson()
    }
}
```

Run synchronous matching off the UI thread. Identity preserves exact UTF-8 without trimming or normalization; feed identifiers must be original public URLs, never tokenized/private URLs. [Native contracts and packaging](docs/native.md) cover clocks, errors, MP3 boundaries, iOS XCFrameworks and Android ABI outputs. Complete runnable examples live in [`examples/swift/Smoke.swift`](examples/swift/Smoke.swift) and [`examples/kotlin/Smoke.kt`](examples/kotlin/Smoke.kt).
