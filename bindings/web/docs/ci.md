# CI checks

Run from the SDK checkout on a hosted runner with Node.js 24 and Rust tooling.
Only tool and dependency installation needs network access. Matching tests
disable fetch and generate every audio input in memory.

```sh
cd bindings/web
rustup show
cargo install wasm-bindgen-cli --version 0.2.108 --locked
sh scripts/check.sh
```

The checked-in Rust toolchain file selects 1.98.1, rustfmt, clippy, and
wasm32-unknown-unknown. The check script runs fmt, Wasm-target clippy with warnings
denied, locked npm installation, locked release Wasm compilation, wasm-bindgen
web generation, actual Wasm Node tests (`tests/*.mjs`), TypeScript positive and
negative API checks, and the streaming Node example. Node 22 or newer also works;
development validation used Node 24.22.3. No root SDK features or source changes
are required.

The build explicitly selects its local `target/` directory, overriding
`CARGO_TARGET_DIR` or Cargo configuration to avoid reading stale artifacts.
Cache Cargo downloads, the pinned wasm-bindgen CLI, and npm's cache if desired;
never reuse generated `pkg/` as evidence that a new source revision passes.
The build requires the standard target linker included in upstream Rust
installations. Constrained environments without it should run the commands above
on a hosted runner rather than replace runtime tests with native Rust tests.

To compare outputs from the same pinned toolchain, build twice into clean package
directories and compare the Wasm, JS, and declarations. This checks deterministic
generation for those inputs; it does not promise bit identity across platforms.

```sh
npm ci --ignore-scripts
npm run build
cp -R pkg pkg-first
rm -rf pkg
npm run build
diff -r pkg-first pkg
rm -rf pkg-first
```

Do not commit `pkg/`, `target/`, `node_modules/`, generated audio, or downloaded
tool binaries. Browser smoke remains a manual static-page check at
`examples/browser.html`; Node tests exercise the same web-target module with
synchronous instantiation. Automated cases compare streaming and batch PCM/MP3
results across arbitrary chunk boundaries, validate explicit EOF and byte counts,
and reject late duplicate anchors. Acoustic tests use generated filtered noise
with gain and off-grid shifts; unknown, replaced, or repeated content is withheld.
The checks require no recording corpus, media decoder, or external service.
