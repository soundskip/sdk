# Soundskip

Rust library and `soundskip` CLI for locating sponsor intervals using exact local audio anchors.

Experimental v0 supports signed 16-bit mono 8 kHz PCM WAV; experimental v1 adds
native raw MP3 frame matching and public-identifier-derived episode keys.
The SDK does not resample, transcode, play audio, or use audio/network services.

**Resolved intervals are candidates, NOT an automatic skip command.** Unchanged
anchors can enclose editorial material. In controlled speech tests, native exact
matching returned two wrong-skip candidates covering 2045 ms of editorial audio;
the acoustic prototype returned one covering 1000 ms. These small constructed
tests do not estimate podcast accuracy. See [speech results](experiments/results-speech.md)
and [synthetic results](experiments/results-synthetic.md) before using a result.

## Quick start

Requires Rust with Cargo. Run from this checkout:

```sh
cargo test --locked
cargo run --locked --example make_demo -- target/demo
cargo run --locked -- mark target/demo/reference.wav \
  --episode demo --start-ms 2000 --end-ms 4000 > target/demo/annotations.json
cargo run --locked -- resolve target/demo/listener.wav \
  --episode demo --annotations target/demo/annotations.json
```

The generator writes deterministic synthetic WAVs. The reference has a 2-second
sponsor gap; the listener has an earlier start and a 700 ms gap. The last command
prints:

```json
{"version":0,"episodeKey":"demo","segments":[{"category":"sponsor","startMs":1500,"endMs":2200}]}
```

`mark` prints the manifest to stdout. Its demo output matches
[`examples/demo.json`](examples/demo.json), the shared body for
`GET /v0/episodes/demo/segments`. This package reads local annotation files; it
does not implement an HTTP client or server. Errors go to stderr with a nonzero
exit status and no result on stdout.

## MP3 and identity

[Native MP3 usage and limits](docs/native-mp3.md) covers v1 identity, exact
frame-index marking, encoded-frame-clock times, offline ffmpeg checks, and
fail-closed behavior. Existing v0 commands below remain compatible.

```sh
cargo run --offline --locked -- identity --kind guid \
  --podcast 550e8400-e29b-41d4-a716-446655440000 --guid ep-1
```

## Matching and validation

The [Soundskip v0 specification](https://github.com/soundskip/protocol/blob/main/SPEC.md)
is the source of truth for the wire contract, validation, exact-window PCM
matching, and shared fixtures. This SDK limits local listener boundaries to
24 hours and returns results sorted by local time.

The library exposes `PcmAudio::read_wav`, `PcmAudio::from_samples`, `mark`,
`Manifest::from_json`, and `resolve`. `from_samples` assumes mono 8 kHz input;
`Manifest::from_json` validates the wire contract. Call `Manifest::validate`
after direct construction or mutation; `resolve` always validates again.

## Limits and checks

Both files must preserve the exact anchor PCM. Re-encoding, gain changes,
resampling, edits within an anchor, or shifts off the 10 ms grid can prevent a
match. Repeated content can make anchors ambiguous. Successful matching proves
only that the anchor windows match; it does not classify the intervening audio.
PCM audio is loaded into memory, and every candidate window is SHA-256 hashed;
large PCM files have not been benchmarked. Annotation input is limited to 1 MiB
and 1024 segments.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

Tests cover the shared digests, earlier/later shifts, variable/empty gaps,
repeated/missing/off-grid anchors, overlaps, strict JSON, WAV validation, and CLI
success/error output using deterministic synthetic audio.

The optional [interoperability workflow](.github/workflows/interoperability.yml)
checks the public SDK, server, and protocol `main` branches weekly and on manual
request. To run the same test with a built Go server and protocol fixtures:

```sh
SOUNDSKIP_SERVER=/path/to/soundskip-server \
SOUNDSKIP_PROTOCOL_FIXTURE=/path/to/protocol/examples/demo.json \
cargo test --locked --test interop -- --ignored --nocapture
```

The test reads the explicit protocol `examples/demo.json` and its adjacent
`matching.json` at runtime. It checks marking, HTTP lookup and 404, then resolves
the matching cases using temporary synthetic WAVs and loopback HTTP. Normal
`cargo test` skips it.

## Offline benchmarks

[Run the local matching benchmark](experiments/README.md) against deterministic
synthetic fixtures or your existing authorized LibriSpeech test-clean files.
It measures abstentions, boundary errors and editorial loss, with no media
downloads. The required CI `check` also runs representative FFmpeg MP3 tests and
synthetic experiment tests. Speech tests are optional and require local files.

[MP3 packet identity](experiments/mp3-packets.md) records the earlier
frame-preservation experiment; neither benchmark changes the v0 protocol.

## License

Unless noted otherwise, this repository is licensed under either
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Dependencies
and other Soundskip repositories have their own licenses.
