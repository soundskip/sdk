# Local matching benchmark

Evaluate paired local files against explicit truth labels, without fetching media.
This benchmark is for SDK developers. It includes generated nonmusic noise and
an optional controlled-splice extension for existing CC BY speech. Unchanged
anchors can enclose editorial material: resolved intervals are candidates, not
an automatic skip command. [Synthetic results](results-synthetic.md) and
[speech results](results-speech.md) record measured wrong skips; neither suite
establishes podcast accuracy.

## Run

Use Python 3.11+, Rust with Cargo, and local `ffmpeg`/`ffprobe` with `libmp3lame`.
Run from the SDK repository root. Build the native CLI from this checkout:

```sh
cargo build --locked
python3 experiments/benchmark.py generate /tmp/soundskip-bench-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-bench-fixtures/suite.json \
  --backend acoustic --repeats 3 --output /tmp/soundskip-acoustic.json
python3 experiments/benchmark.py run /tmp/soundskip-bench-fixtures/suite.json \
  --backend native --cli target/debug/soundskip \
  --repeats 3 --output /tmp/soundskip-native.json
SOUNDSKIP_BENCH_CLI="$PWD/target/debug/soundskip" SOUNDSKIP_BENCH_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_*.py' -v
cargo test --locked --test mp3_ffmpeg -- --ignored
```

The fixture directory must be empty. Use `generate --without-ffmpeg DIRECTORY`
for WAV-only cases. Keep generated audio and local reports outside Git. Cargo
can build with `--offline` once dependencies are cached. The benchmark never
fetches media or invokes a network matching service.

The required CI `check` installs local codec tools and runs both the ignored Rust
FFmpeg tests and Python synthetic/native/codec tests. It needs no corpus, media
downloads or credentials. Optional speech integration tests are skipped unless
`SOUNDSKIP_BENCH_SPEECH` points to existing local files; see
[speech reproduction](results-speech.md#reproduction) for filenames, rights and
commands. The committed [selection manifest](librispeech-test-clean.json) and
[attribution notice](speech-attribution.md) remove any need for a private
preparation manifest. No audio or third-party license text is committed.

The native adapter invokes `mark FILE --episode KEY --version 1` with either
`--start-ms/--end-ms` for WAV or `--start-frame/--end-frame` for MP3, then
`resolve FILE --episode KEY --annotations FILE`. No sibling checkout is a runtime
or published dependency. See [benchmark details](benchmark.md) for input contracts
and metric definitions, and [provider metadata](provider-notes.md) for the
separate offline assertion adapter.
