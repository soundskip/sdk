# Local matching simulations

Generate seeded nonmusic PCM and measure candidate intervals against construction truth, entirely offline.

These tools are for SDK developers. Resolved boundaries can enclose editorial
material; reports expose that failure and never authorize automatic skipping.
No recordings, external speech corpus, downloads, or credentials are required.

## Run

Use Python 3.11+ from the SDK repository root:

```sh
python3 -m unittest discover -s experiments -p 'test_*.py' -v
python3 experiments/simulation.py --profile smoke --output /tmp/soundskip-smoke.json
```

The envelope prototype deliberately fails the safety gate and exits 1. Its
editorial-substitution cases show why surrounding anchors are insufficient.
JSON reports retain every failure. Codec cases are explicitly `not-run` unless
you add `--ffmpeg` with local FFmpeg and `libmp3lame` installed.

```sh
python3 experiments/simulation.py --profile comprehensive --ffmpeg \
  --output /tmp/soundskip-comprehensive.json
```

This runs 2,200 seeded cases in one matcher process, including an hour-long
rendition. [Simulation details](simulation.md) describe coverage, thresholds,
performance accounting, and adapters for new Rust APIs. The
[seeded snapshot](results-seeded.md) records measured failures and a codec timeout.

## Exact CLI checks

With Rust/Cargo and local FFmpeg/ffprobe installed:

```sh
cargo build --locked
python3 experiments/benchmark.py generate /tmp/soundskip-bench-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-bench-fixtures/suite.json \
  --backend native --cli target/debug/soundskip \
  --repeats 3 --output /tmp/soundskip-native.json
SOUNDSKIP_BENCH_CLI="$PWD/target/debug/soundskip" SOUNDSKIP_BENCH_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_*.py' -v
cargo test --locked --test mp3_ffmpeg -- --ignored
```

The fixture directory must be empty. Add `--without-ffmpeg` to `generate` for
WAV-only cases. [The paired-file contract](benchmark.md) retains generic local
truth compatibility; it is not a data collection workflow. That older runner
isolates each case in a process. The seeded runner avoids that startup cost.
Keep generated audio and full reports outside Git.

[Historical noise](results-synthetic.md) and [historical controlled speech](results-speech.md)
pages preserve earlier measurements, not current seeded-suite results or podcast
accuracy claims. The speech inputs and generator are not part of this workflow.
