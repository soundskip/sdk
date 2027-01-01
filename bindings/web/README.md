# Soundskip web binding

In-memory v1 identity and exact PCM/MP3 annotation matching in browser WebAssembly.

Use this binding with audio already available to your application. Calls return
candidate intervals with their clock and exact-anchor evidence; they never play,
upload, or skip audio. Decoding, resampling, streaming, and acoustic matching are
outside this API.

## Build

Requires Rust 1.98.1 with the wasm32 target, Node.js 22 or newer, npm, and
wasm-bindgen-cli 0.2.108. From this directory:

```sh
rustup show
cargo install wasm-bindgen-cli --version 0.2.108 --locked
npm ci --ignore-scripts
npm run build
npm test
npm run test:types
npm run example
```

The toolchain file pins Rust and its Wasm target. Cargo.lock and package-lock.json
pin dependencies. The build rejects a mismatched wasm-bindgen CLI and writes
ignored output to `pkg/browser/`. Commit source and locks, not generated output.

The Node example uses generated noise samples and prints a candidate interval
from 2000 to 3000 milliseconds with clock `pcm-8000hz`. Tests execute the built
Wasm, including MP3 frame matching and failure cases; native Rust tests are not a
substitute.

## Usage

```ts
import { createSoundskip } from "./pkg/browser/index.js";

const soundskip = createSoundskip(wasmBytes); // Uint8Array supplied by the application
const podcast = soundskip.podcastKey("guid", publisherPodcastGuid);
const episode = soundskip.episodeKey(podcast, rssItemGuid);
const manifest = soundskip.markPcm(mono8kSamples, episode, 2000, 3000);
const result = soundskip.resolvePcm(listenerMono8kSamples, episode, JSON.stringify(manifest));
// result.clock === "pcm-8000hz"; result.evidence === "exact-boundary-anchors"
```

Initialization accepts loaded Wasm bytes or a WebAssembly.Module and does no I/O.
Operations use Int16Array PCM samples or Uint8Array MP3 bytes. See
[the API contract](docs/api.md) for clocks, errors, and exact-match limitations,
and [CI instructions](docs/ci.md) for the complete check command.

After building, `examples/browser.html` can run on an existing local static host.
It loads only the Wasm code and generates its samples in memory. No audio files
or external service are needed. The browser page is a manual example; the
automated runtime tests use Node's WebAssembly engine.

License: MIT OR Apache-2.0, matching the SDK.
