# Native MP3 matching (experimental v1)

The SDK matches SHA-256 anchors over eight consecutive whole MPEG-1 Layer III frames. It reads local files without decoding audio or invoking ffmpeg. Both anchors must occur exactly once in the entire listener file. Missing, repeated, reversed, or overlapping anchors fail the whole resolution; reference times never fill in a failed match. Adjacent anchors produce no interval.

## CLI

Build with `cargo build --offline --locked`. Supply a v1 episode key derived from public podcast and episode identifiers:

```sh
target/debug/soundskip identity --kind guid \
  --podcast 550e8400-e29b-41d4-a716-446655440000 --guid ep-1
```

The JSON contains `podcastKey` and `episodeKey`. Add `--audio FILE` to hash the entire local file and include `renditionId`. The rendition ID is local diagnostic data, not a public lookup requirement. Rendition hashing accepts regular files only and bounds reads to the initial length plus one byte; observed length changes fail. Keep the file and path stable while hashing because same-length edits may go undetected. Each identifier must contain 1 to 4096 UTF-8 bytes and no NUL. Inputs are case-sensitive and retain whitespace; there is no trimming, URL canonicalization, or Unicode normalization. Use `--kind feed` only for the publisher's public feed URL, preserving its original value across redirects. Never supply a private or tokenized feed. Missing RSS item GUIDs require explicit trusted aliases, not guessed identities.

Set `EPISODE_KEY` to the returned `episodeKey`, then mark zero-based raw frame boundaries in your local files:

```sh
target/debug/soundskip mark reference.mp3 --episode "$EPISODE_KEY" --version 1 \
  --start-frame 80 --end-frame 120 > annotations.json
target/debug/soundskip resolve listener.mp3 --episode "$EPISODE_KEY" \
  --annotations annotations.json
```

The start boundary identifies the first frame inside the interval; the exclusive end identifies the first frame after it. Both boundaries need eight surrounding frames. Alternatively use `--start-ms N --end-ms N`, with each number exactly equal to `floor(frame_index * 1152 * 1000 / sample_rate)`. The CLI rejects times between frame boundaries and mixed time/frame options. These are encoded-frame-clock positions, including encoder delay and padding, not decoded-player positions. Metadata tags do not advance the frame clock.

The default `mark` command remains v0 PCM WAV. For v1 millisecond marking, the CLI recognizes RIFF/WAVE input as PCM and otherwise requires MP3. Resolving a v1 document dispatches by its homogeneous algorithm; PCM v1 documents retain the v0 10 ms grid and one-second anchor rules. The library exposes `mark_pcm_v1` for PCM and `mp3::{mark, mark_frames, resolve}` with `mp3::Mp3Audio` for MP3. All errors produce a nonzero exit status and no partial JSON on stdout.

## Limits

Only MPEG-1 Layer III at a constant sample rate is supported. MP3 input is capped at 512 MiB and 24 hours on the encoded frame clock, with at most 16 MiB of leading ID3v2.2/2.3/2.4 and trailing ID3v1 metadata combined. Unsupported trailing tag types fail closed. Xing/Info/VBRI seek headers are rejected. Independent encodes, transcoding, gain changes, or edits inside anchors do not preserve raw bytes and will generally fail. Matching proves anchor identity, not that the intervening audio is an advertisement. Frame removal can also disrupt MP3 bit-reservoir dependencies; the synthetic test edits are not an audio-editing recipe. The matcher neither decodes MP3 payloads nor verifies their audibility; frame structure validation is not a substitute for a hardened player.

Annotation input is limited to 1 MiB and 1024 segments. Segment categories are `sponsor`; v1 episode keys and anchor digests are exactly 64 lowercase hexadecimal characters. Algorithms cannot be mixed in one document. Unknown/duplicate fields, noninteger times, and unsupported algorithms are rejected. Public wire matching has no acoustic or fuzzy fallback.

This experiment makes no public service, public evidence-export, or community-data license grant. Write services remain private to invited participants using their own authorized synthetic annotations pending explicit consent and licensing decisions.

## Offline checks

The default `cargo test` uses synthetic frame bytes without external tools. The required CI `check` also runs representative encoder-output tests using local FFmpeg with `libmp3lame`, plus [synthetic benchmark tests](../experiments/README.md). To run the encoder tests locally:

```sh
cargo test --offline --locked --test mp3_ffmpeg -- --ignored
```

The tests generate seeded synthetic noise in temporary directories and exercise frame marking, changed prefix/gap lengths, no-fill omission, late ambiguity, damaged anchors, seek-header rejection, unsupported MPEG versions, and truncation. They do not download or commit audio. Set `SOUNDSKIP_FFMPEG` to an explicit executable path if needed. Use `-write_xing 0` when generating compatible MP3 fixtures.
