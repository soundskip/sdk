# Local matching benchmark

Evaluate paired local files against explicit truth labels, without fetching media.
This experiment is for SDK maintainers. It includes generated nonmusic noise
and an optional controlled-splice extension for supplied CC BY speech. No real
podcast pairs or listening-labeled corpus were supplied. These results cannot
establish podcast accuracy or justify automatic skipping.

## Run

Use Python 3.11 or later. The full fixture set also needs local `ffmpeg` and
`ffprobe` with `libmp3lame`; neither tool downloads anything.

```sh
python3 experiments/benchmark.py generate /tmp/soundskip-bench-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-bench-fixtures/suite.json \
  --backend acoustic --output /tmp/soundskip-acoustic.json
python3 -m unittest discover -s experiments -p 'test_*.py' -v
```

The fixture directory must be empty. Use `generate --without-ffmpeg DIRECTORY`
for the WAV-only cases. Keep generated audio and local reports outside Git.

The native backend requires an SDK CLI that implements experimental v1 marking
and resolving. This branch changes only experiments; it does not add native SDK
support. Build that SDK offline with its own target directory, then pass the
executable explicitly:

```sh
CARGO_TARGET_DIR=/tmp/soundskip-bench-target \
  cargo build --offline --locked --manifest-path /path/to/ready-sdk/Cargo.toml
python3 experiments/benchmark.py run /tmp/soundskip-bench-fixtures/suite.json \
  --backend native --cli /tmp/soundskip-bench-target/debug/soundskip \
  --repeats 3 --output /tmp/soundskip-native.json
SOUNDSKIP_BENCH_CLI=/tmp/soundskip-bench-target/debug/soundskip \
  SOUNDSKIP_BENCH_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_*.py' -v
```

With the authorized local LibriSpeech subset described in
[controlled speech results](results-speech.md), generate derived speech pairs
without downloading or committing audio:

```sh
python3 experiments/speech_fixtures.py /path/to/local-librispeech-subset /tmp/soundskip-speech-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend acoustic --output /tmp/soundskip-speech-acoustic.json
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend native --cli /tmp/soundskip-bench-target/debug/soundskip \
  --output /tmp/soundskip-speech-native.json
```

The CLI adapter invokes `mark FILE --episode KEY --version 1` with either
`--start-ms/--end-ms` for WAV or `--start-frame/--end-frame` for MP3, then
`resolve FILE --episode KEY --annotations FILE`. No sibling checkout is a runtime
or published dependency. See [benchmark details](benchmark.md) for the input
contract and metric definitions, [synthetic results](results-synthetic.md) for a
measured snapshot and its limitations, and [provider metadata](provider-notes.md)
for the separate offline assertion adapter.
