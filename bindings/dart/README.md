# Soundskip Dart FFI

Experimental Dart wrapper for offline Soundskip native identity and exact local matching.

It accepts `Int16List` PCM or `Uint8List` MP3 buffers and annotation strings.
Each synchronous call frees its native inputs and result in `finally`/arena
cleanup before returning or throwing. No native result handle escapes, no
finalizer is needed, and the wrapper has no `dispose()` method. Keep the supplied
dynamic library loaded while using the wrapper.

## Try it

Use Dart 3.7 or newer and stable Rust. From the SDK checkout on Linux:

```sh
cargo build --locked --manifest-path bindings/native/Cargo.toml
(cd bindings/dart && dart pub get --enforce-lockfile)
SOUNDSKIP_NATIVE_LIBRARY="$PWD/bindings/native/target/debug/libsoundskip_native.so" \
  bindings/dart/tool/check.sh
```

The check runs Dart formatting, analysis, the consumer smoke, and a synthetic
PCM example. Expected example output:

```text
pcm-s16-mono-8000hz: 2000..4000 ms (exact-whole-listener-unique-anchors)
```

Use the same commands on a hosted Linux runner with Rust, a C compiler, and
Dart installed; run `bindings/native/scripts/check.sh` there as well. No changes
to the root Cargo project or root test requirements are needed. On macOS use
the `.dylib` path. On Windows load `soundskip_native.dll`; packaging and
platform consumer tests remain the integrator's responsibility.

## Usage

Add this package as a local path dependency, then supply an explicit library path:

```dart
import 'package:soundskip_native/soundskip_native.dart';

final sdk = SoundskipNative.open('/absolute/path/to/libsoundskip_native.so');
final podcast = sdk.podcastKey(kind: 'guid', identifier: 'synthetic-podcast');
final episode = sdk.episodeKey(podcastKey: podcast, guid: 'synthetic-episode');
// pcm is an Int16List already normalized to mono 8000 Hz.
final annotation =
    sdk.markPcm(pcm, episodeKey: episode, startMs: 2000, endMs: 4000);
final candidates =
    sdk.resolvePcm(pcm, episodeKey: episode, annotations: annotation);
```

[example/synthetic.dart](example/synthetic.dart) is runnable without media files.
`markMp3Frames` and `resolveMp3` accept raw MP3 bytes, with an exclusive end
frame for marking. Resolutions carry an explicit `clock`, exact-anchor
`evidence`, an episode key, and an immutable list of candidate intervals.
Identity strings use exact UTF-8 bytes; malformed UTF-16 strings are rejected
instead of silently replacing surrogates.

Native failures throw `SoundskipException` with the ABI status and diagnostic.
Wrapper bounds checks throw `RangeError` before integers can wrap through
`uint32_t`. Audio remains local, and calls require no server, credentials, or
network access after dependencies are installed. Large synchronous matches can
block a UI isolate; move the complete call to a worker isolate for UI use.

The [native contract](../native/README.md) defines clocks, limits, and MP3
restrictions. Exact anchors cannot distinguish editorial material or replacement
ads between boundaries; candidates never authorize automatic skipping.
