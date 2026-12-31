# Soundskip

Rust library and `soundskip` CLI for locating sponsor intervals in unchanged PCM audio.

This is the first end-to-end experiment, not a stable v1 or a production skip
policy. It accepts only signed 16-bit mono 8 kHz PCM WAV files. It does not
resample, transcode, play audio, or use audio/network services.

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

## Matching and validation

`pcm8k-sha256-v0` hashes the 8,000 signed 16-bit little-endian samples immediately
before `[startMs,endMs)` and the 8,000 immediately after it, without a WAV header.
The episode key is caller-supplied ASCII matching `[a-z0-9][a-z0-9_-]{0,63}`.
Reference times are decimal integers on a 10 ms grid with
`1000 <= startMs < endMs <= 86400000`. Only `sponsor` segments, version `0`, and
lowercase 64-character hex digests are accepted. Unknown, duplicate, and missing
fields, fractional numbers, and exponent notation are rejected. Empty segment
arrays are valid.

Resolution searches the listener's 10 ms grid. Each anchor must occur exactly
once in the whole file, in order, without overlapping the other anchor. This SDK
limits local listener boundaries to 24 hours; this output limit is SDK-specific,
not a protocol requirement. Zero-length gaps are omitted before checking for
overlap. Results are sorted by local time; overlapping nonempty intervals decline
the whole resolution. Missing or repeated anchors fail even if reference times
would fit.
There is no timestamp fallback or approximate matching.

The library exposes `PcmAudio::read_wav`, `PcmAudio::from_samples`, `mark`,
`Manifest::from_json`, and `resolve`. `from_samples` assumes mono 8 kHz input;
`Manifest::from_json` validates the wire contract. Call `Manifest::validate`
after direct construction or mutation; `resolve` always validates again.

## Limits and checks

Both files must preserve the exact anchor PCM. Re-encoding, gain changes,
resampling, edits within an anchor, or shifts off the 10 ms grid can prevent a
match. Repeated content can make anchors ambiguous. Successful matching proves
only that the anchor windows match; it does not classify the intervening audio.
All audio is loaded into memory, and every candidate window is SHA-256 hashed;
large files have not been benchmarked.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
```

Tests cover the shared digests, earlier/later shifts, variable/empty gaps,
repeated/missing/off-grid anchors, overlaps, strict JSON, WAV validation, and CLI
success/error output using deterministic synthetic audio.

The optional [interoperability workflow](.github/workflows/interoperability.yml)
checks the public SDK, server, and protocol `main` branches weekly and on manual
request. To run the same test with a built Go server and a protocol demo fixture:

```sh
SOUNDSKIP_SERVER=/path/to/soundskip-server \
SOUNDSKIP_PROTOCOL_FIXTURE=/path/to/protocol/examples/demo.json \
cargo test --locked --test interop -- --ignored --nocapture
```

The test uses temporary synthetic WAVs and loopback HTTP; normal `cargo test`
skips it. It checks marking, HTTP lookup and 404, shifts, variable gaps, and no-fill.

## Offline experiments

[MP3 packet identity](experiments/mp3-packets.md) tests frame-preserving edits
against independent encodes using local synthetic noise. It is separate from
the WAV-only SDK and does not change the v0 protocol.

## License

The SDK source, examples, and tests are licensed under either
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Dependencies
and other Soundskip repositories have their own licenses.
