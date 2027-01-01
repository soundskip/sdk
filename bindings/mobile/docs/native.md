# Native contracts and packaging

## Generation

From the SDK checkout, run:

```sh
bindings/mobile/scripts/generate.sh       # both languages
bindings/mobile/scripts/generate.sh swift # or kotlin
```

The script builds a host release library, then uses the same pinned UniFFI version to extract metadata and generate sources. It writes only `bindings/mobile/{target,build}`. The generator's `bindgen` feature is host tooling; mobile builds use default features and do not compile the generator. Do not pass `--all-features` to mobile target builds. `Cargo.lock` belongs to this crate; no parent workspace or root dependency edits are needed.

Outputs are `build/generated/swift/{SoundskipMobile.swift,SoundskipMobileFFI.h,SoundskipMobileFFI.modulemap}` and `build/generated/kotlin/org/soundskip/mobile/soundskip_mobile.kt`. Regenerate after every API change and distribute each generated binding with its matching native binary. Generated startup checks reject incompatible UniFFI contracts. Never hand-edit or commit these outputs.

`scripts/smoke-swift.sh` compiles the generated Swift module, links the Rust shared library, compiles a separate consumer and runs it. It supports macOS and Linux hosts with Swift installed. `scripts/smoke-kotlin.sh` compiles a separate JVM consumer against the generated Kotlin source and runs it through JNA. Both validate identity vectors, typed failures, PCM marking/resolution, serialized annotations, MP3 path/bytes constructors, shifted boundaries and repeated-anchor rejection.

## Data and errors

`PcmAudio.fromSamples` accepts `[Int16]` in Swift or `List<Short>` in Kotlin. Samples must already be mono 8000 Hz. `fromWav` requires a regular signed 16-bit mono 8000 Hz PCM WAV. Neither entry point decodes compressed audio, mixes channels or resamples. Millisecond marks use a 10 ms grid, start at or after 1000 ms, and require one second of context on both sides. Native constructors copy input; budget for both foreign and Rust allocations. Full audio and indexes remain in memory until handles are released.

`Mp3Audio.fromBytes` accepts Swift `Data` or Kotlin `ByteArray`; `fromPath` reads a regular local file. The core caps MP3 input at 512 MiB and 24 hours and excludes supported ID3 tags. Only supported MPEG-1 Layer III envelopes pass; Xing/Info/VBRI and malformed/truncated input fail. This checks frame envelopes, not compressed payloads or CRC correctness. `frameCount`, `sampleRate` and `boundaryMs(frame)` let callers select exact encoded-frame boundaries, including the exclusive stream end. Marks require eight frames on each side. For example, 44100 Hz frame boundaries 8 and 20 map to 208 and 522 ms. A 209 ms request fails instead of rounding.

Both `markVerified(MarkRequest)` methods resolve the new annotation against the complete reference rendition before returning. `resolve(episodeKey, annotation)` scans the complete listener rendition, including late duplicates. Missing or repeated anchors, wrong episode keys, reversed boundaries and overlapping intervals fail the entire call. There is no time-based or approximate fallback. Empty annotations and zero-length resolved gaps yield no intervals. `Annotation.fromJson` validates strict v1 JSON with core limits, rejecting unknown/duplicate fields and v0. Parsing validates wire structure, not suitability for a particular recording; only resolution verifies the recording.

`ExactResolution` carries `episodeKey`, `clock`, `evidence` and `intervals`; each interval has `category`, `startMs` and exclusive `endMs`. `Clock.pcm8Khz` names the supplied normalized PCM clock. `Clock.encodedMp3Frames` excludes decoder delay, padding and player timing offsets; do not apply these times directly to decoded playback without an explicit mapping. Evidence is exact whole-rendition anchor uniqueness, not a probability or evidence about the content inside the gap. Editorial replacement between the anchors remains undetectable.

Swift throws `MobileError`; Kotlin throws sealed `MobileException` subclasses. Variants retain invalid-input/annotation/audio, file I/O, identity mismatch, missing/ambiguous anchor with zero-based segment and side, anchor ordering and overlapping intervals. WAV decode failures and MP3 reader failures map to invalid-audio; identity/WAV preflight I/O maps to I/O. Human-readable `detail` may contain OS diagnostics; avoid uploading it without review. Treat all failures as no candidates. Catch specific variants rather than matching strings:

```swift
do {
    let candidates = try listener.resolve(episodeKey: episode, annotation: annotation)
} catch MobileError.AmbiguousAnchor(let segment, let side) {
    // Repeated anchors cannot establish unique local boundaries.
}
```

```kotlin
try {
    val candidates = listener.resolve(episodeKey, annotation)
} catch (error: MobileException.AmbiguousAnchor) {
    val segment = error.segment
    val side = error.side
}
```

Kotlin should close native objects with `use`; explicitly import `org.soundskip.mobile.Annotation` to avoid Kotlin's built-in `Annotation`. Swift releases handles through ARC. Objects are immutable and may be reused; operations are synchronous, allocate, and cannot be cancelled. These APIs open ordinary filesystem paths, not Android `content://` URIs or iOS security-scoped URLs. Obtain access in app code, then use a readable local path or samples/bytes. Inputs must remain stable while Rust reads them. No calls perform networking, collect history or publish contributions.

## iOS

Requires macOS, Xcode and its iOS SDKs, stable Rust with these targets, and Python 3:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
bindings/mobile/scripts/smoke-swift.sh
IPHONEOS_DEPLOYMENT_TARGET=13.0 bindings/mobile/scripts/package-ios.sh
```

The script builds an arm64 device static library, combines arm64/x86_64 simulator libraries with `lipo`, and creates `build/ios/SoundskipMobileFFI.xcframework` using `xcodebuild -create-xcframework`. It also copies the generated `SoundskipMobile.swift` to `build/ios/`. No signing, developer account or deployment is needed for this packaging step. The deployment target must match the app's minimum version.

Add the XCFramework to the app's linked libraries with **Do Not Embed** because it contains static libraries. Add the generated Swift source to the app target; it imports the XCFramework's `SoundskipMobileFFI` Clang module. Calls are then available in that target without importing a separate Swift module. To import `SoundskipMobile` from another target, compile that source in a Swift framework target named `SoundskipMobile` which links the XCFramework. Archive a simulator consumer before distributing; packaging alone does not validate application linker settings. The host smoke covers a separate Swift module but does not replace an iOS application build.

## Android

Requires a supported Android NDK host, NDK r27c (27.2.12479018), stable Rust targets, Kotlin 2.1+ and cargo-ndk 4.1.2. Set `ANDROID_NDK_HOME` to the installed NDK directory; no Android account is needed.

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
bindings/mobile/scripts/package-android.sh
```

Outputs are `build/android/jniLibs/{arm64-v8a,armeabi-v7a,x86_64}/libsoundskip_mobile.so` and `build/android/kotlin/org/soundskip/mobile/soundskip_mobile.kt`. Copy both source trees into an Android library or app's corresponding `src/main/jniLibs/` and `src/main/java/` directories. Enable the Kotlin Android plugin. Use `minSdk = 23` to match the script's native API floor, and add the Android JNA AAR, not the desktop jar:

```kotlin
android {
    defaultConfig { minSdk = 23 }
}
dependencies {
    implementation("net.java.dev.jna:jna:5.17.0@aar")
}
```

The AAR supplies JNA's `libjnidispatch.so`; the Rust library is a separate artifact. Keep all ABI sets aligned. Generated Kotlin loads `soundskip_mobile` through JNA. If the app enables shrinking, preserve JNA and generated binding classes in consumer ProGuard rules:

```text
-keep class com.sun.jna.** { *; }
-keep class org.soundskip.mobile.** { *; }
```

Package a debug APK/AAR and exercise a device/emulator consumer before distribution. The JVM smoke validates JNA calls on Linux but cannot validate Android packaging, ABI selection or shrinking. iOS and Android cross-build scripts are provided but have not run in the local Linux environment.

## Extension

Keep exact v1 `Annotation` JSON and `ExactResolution` semantics unchanged when adding player features. Decoder output should enter through normalized PCM with its explicit playback mapping. Acoustic documents need separate opt-in types and evidence, with threshold scores distinguished from probabilities. Future client transport should be caller-owned, with explicit contribution initiation. Add new objects for those APIs after core integration; this crate makes no references to unavailable decoder, acoustic, client or player modules.
