# Audio decoding

Enable the optional `media` feature to decode local MP3, AAC-LC in ADTS or M4A,
and PCM WAV into mono signed i16 samples at 8000 Hz. Decoding uses pure Rust;
FFmpeg and native codec libraries are not runtime dependencies. Existing exact
PCM and raw MP3 anchor APIs remain unchanged.

```rust
use soundskip::media::{self, Control, DecodeEvent, DecodeOptions};

fn process(path: &std::path::Path) -> Result<(), media::MediaError> {
    let options = DecodeOptions::default();
    let summary = media::decode_file(path, &options, |event| {
        match event {
            DecodeEvent::Samples(block) => {
                consume_pcm(block.start_sample, block.samples);
            }
            DecodeEvent::Opened(source) => println!("{source:?}"),
            DecodeEvent::Progress(progress) => println!("{progress:?}"),
        }
        Control::Continue
    })?;
    println!("{summary:?}");
    Ok(())
}

fn consume_pcm(_start_sample: u64, _samples: &[i16]) {}
```

Callbacks borrow each block; copy samples only if retention is needed. Blocks
have contiguous zero-based `start_sample` offsets and at most `block_samples`
samples. Defaults are 800 samples per block, a 1 GiB underlying read budget,
and 24 hours of normalized output. The byte budget includes probe reads and
rereads after seeks. `DecodeProgress::decoded_frames` counts per-channel source
frames; `output_samples` counts samples already delivered to the callback.

Return `Control::Cancel` to stop with `MediaError::Cancelled`. A cloned
`options.cancellation` token can also cancel from another thread, including
during probing. Checks occur between reads and packets and at callbacks; they
cannot interrupt a blocked `Read`. Output delivered before any error or
cancellation is provisional and must not become a completed matching result.

## Input and seeking

`decode_reader(reader, extension_hint, &options, callback)` accepts an owned
`Read + Send + Sync + 'static` input. It does not buffer the entire recording or
simulate seekability. Ordinary WAV, MP3, and ADTS emit progressively. M4A with
metadata before its media data, such as `faststart` files, can work progressively.
Tail-metadata M4A and other seek-dependent layouts can fail; use `decode_file`
or `decode_seekable(reader, byte_len, extension_hint, &options, callback)`.
The latter accepts `Read + Seek + Send + Sync + 'static`; `byte_len` is the total
length or `None` if unknown. Readers must begin at the recording's beginning.

There is no arbitrary seek or resume API. Starting from the beginning preserves
codec history and a stable normalization clock. Discontinuous packet timestamps,
midstream sample-rate or channel-layout changes, and multiple-track containers
fail rather than silently selecting a new interpretation. Supported sources have
1 to 8 channels and a fixed sample rate from 1000 through 192000 Hz. Other codecs,
AAC profiles, encrypted media, and unsupported containers return errors.

## Clock and normalization

Every block uses `Clock::DecodedPcm`: time zero is the first decoded audio frame,
and `start_sample / 8000` gives seconds in that clock. Gapless trimming is disabled.
Encoder priming and final coded padding remain; M4A edit lists and playback
trims are not applied. These offsets need an explicit, player-specific mapping
before use as playback positions. They are not raw MP3-frame timestamps or a
substitute for the exact MP3 anchor clock.

The mono mix averages non-LFE channels with weights summing to one, independently
of their channel order. It excludes LFE channels, rejects non-finite samples,
clamps finite source samples to full scale, and saturates the i16 result.
Opposite-polarity channels can cancel. The mix is intended for matching, not
cinema playback or loudness normalization.

A Blackman-windowed sinc filter suppresses aliases before downsampling. It uses
256 fractional phases, a cutoff at 90% of the lower Nyquist frequency, and a
radius scaled to the source rate. Rational integer positions avoid accumulated
clock drift. Zero padding at both ends compensates filter lookahead without
adding output delay; exactly `ceil(decoded_frames * 8000 / source_rate)` samples
are emitted on success. At 8000 Hz, conversion bypasses the filter. Boundary
transients and quantization mean this is not a promise of bit-identical PCM
across decoder versions or codecs.

## End-of-input and limits

`EndStatus::DeclaredDurationReached` means decoded audio and packet timestamps
reached the available declared duration. It does not authenticate the recording
or validate every container byte. A short declared duration returns
`MediaError::Truncated`; decoder errors fail without packet concealment or retry.

ADTS and MP3 without trustworthy duration metadata return
`EndStatus::UnverifiedEof`. Their demuxers can report the same EOF for a clean
ending and a partial final packet. A caller must establish input completeness
separately and must not interpret this status as proof of a complete recording.
Unknown-duration fragmented inputs have the same limitation.

The normalizer retains bounded FIR history, a fixed-size decoded conversion
buffer, and one callback block. Encoded packets above 1 MiB and decoded packets
above 65536 frames are rejected. These checks do not make the backend a memory
sandbox: container parsing happens before packet checks, and MP4 sample tables
and some metadata allocations depend on the container. Apply process-level
limits when handling untrusted media.

## Dependencies and checks

Symphonia 0.5.5 and its codec/container crates use MPL-2.0. The optional dependency
keeps its own file-level license obligations; the SDK remains MIT OR Apache-2.0.
Redistribution must retain dependency notices and meet MPL source obligations,
especially for modifications to dependency files. Enabled features are `aac`,
`isomp4`, `mp3`, `pcm`, and `wav`, with Symphonia defaults disabled. Transitive
licenses are permissive MIT, Apache-2.0, and BSD-3-Clause alternatives or
combinations; no GPL codec or external native library is enabled.

Run the pure Rust PCM, mix, filter, clock, cancellation, and limit checks with:

```sh
cargo test --locked --features media --test media_normalize
```

Generate temporary deterministic stereo-noise fixtures with a local FFmpeg
installation and run AAC/M4A/MP3 decoding, independent decoder/mix comparisons,
priming and padding clocks, progressive input, seeking limits, and truncation
checks with:

```sh
cargo test --locked --features media --test media_ffmpeg -- --ignored
```

Set `SOUNDSKIP_FFMPEG` if the executable is not named `ffmpeg`. Tests retain no
generated media in the repository and use no recordings or network audio.
