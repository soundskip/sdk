# Incremental exact matching

`PcmStreamResolver` and `Mp3StreamResolver` scan input in caller-sized chunks without retaining the recording. They produce a `Resolution` only after a successful whole-input `finish`. Both use the existing manifest and exact anchor algorithms; no v0/v1 wire fields change.

## PCM input

Feed unchanged mono signed i16 samples at 8000 Hz. Chunk boundaries can fall anywhere between samples, including inside an anchor or between 10 ms grid points. The resolver preserves the original one-second windows and 10 ms search grid. It performs no decoding, resampling, or mixing. A decoder can feed samples before a download completes; the caller must still verify complete decoding and transport EOF before finishing.

```rust,no_run
use soundskip::{Error, Manifest, Resolution};
use soundskip::stream::{PcmStreamResolver, StreamEnd};

fn resolve_blocks(
    key: &str,
    manifest: &Manifest,
    blocks: impl Iterator<Item = Result<Vec<i16>, Error>>,
    expected_pcm_bytes: u64,
) -> Result<Resolution, Error> {
    let mut resolver = PcmStreamResolver::new(key, manifest)?
        .with_expected_input_bytes(expected_pcm_bytes)?;
    for block in blocks {
        resolver.push(&block?)?;
    }
    // The producer must report truncated/failed downloads or decoding as errors.
    resolver.finish(StreamEnd::Complete)
}
```

The optional expected length counts decoded PCM bytes, two bytes per sample. It must be even and no greater than 24 hours of mono 8000 Hz i16 samples. A compressed file's Content-Length is not a PCM length.

## MP3 input

`Mp3StreamResolver::new(key, manifest)` accepts raw MP3 bytes through `push(&[u8])`. It parses frames as bytes arrive, including chunks inside MPEG headers, compressed frames, ID3 headers, bodies, and footers. It shares MPEG/ID3 validation helpers with `Mp3Audio` and applies the same framing rules. It does not decode or verify compressed payloads or CRCs.

Only MPEG-1 Layer III is supported, at a constant 32000, 44100, or 48000 Hz, with supported bitrate/padding/channel/CRC combinations. Leading ID3v2 tags and an optional trailing ID3v1 tag do not affect frame time. Xing, Info, VBRI, unsupported headers, changing sample rates, junk, and incomplete frames/tags fail closed. There is no byte resynchronization.

`.with_expected_input_bytes(length)` counts the complete raw MP3 input, including metadata. The constructor and builder return errors for invalid manifests, identities, algorithms, or limits. After any `push` error, later pushes and finish always fail.

## Completion and playback safety

`push` returns `Progress` counters only. A late duplicate can invalidate anchors that matched hours earlier, so even an apparently complete pair cannot produce a safe interval before EOF. Missing or ambiguous anchors never fall back to reference times or approximate matching. Finish also checks anchor order and local interval overlap. Adjacent anchors represent an absent insertion and produce no interval. Segments are sorted by local time.

`finish(StreamEnd::Incomplete)` always fails, including when the prefix contains every requested anchor. Use `StreamEnd::Complete` only after the transport and decoder/container verify complete input. Set an expected input byte length when available: overflow fails during push, and a length mismatch fails at finish. Without an external length or equivalent completion check, no audio parser can identify a missing suffix that ends at a valid sample or frame boundary.

PCM intervals use decoded 8000 Hz sample time. Raw MP3 intervals use the encoded MPEG frame clock, with integer milliseconds floored exactly as in the existing resolver. MP3 encoder delay and player seek behavior can separate those clocks. A player must establish its clock mapping before using raw MP3 intervals. This module does not operate playback or automatically skip anything.

Exact boundary evidence leaves an editorial blind spot: matching anchors do not identify or validate the content between them. Changed editorial material between unchanged boundaries can yield the same candidate annotation interval.

## Progress, cancellation, and indexing

Both resolvers offer `push_with(chunk, &mut observer)`, where the observer is `FnMut(StreamEvent) -> ControlFlow<()>`. `StreamEvent::Fingerprint` runs for each hashed window, and `StreamEvent::Progress` runs at the end of each successful push. Returning `ControlFlow::Break(())` cancels irreversibly. Metadata bodies have no fingerprints; choose bounded input chunks to bound cancellation latency there. Dropping a resolver also discards the scan.

`Progress` includes the input byte count, audio units, number of windows actually hashed, and retained audio payload size. `ExactClock::Pcm8kSamples` uses sample units; `ExactClock::Mp3Frames` uses frame units. No observer is stored after a call. With an empty manifest and no observer, hashing is unnecessary and skipped; input framing and limits still apply.

`Fingerprint` contains a clock, window-start offset, and SHA-256 digest and supports strict Serde serialization/deserialization. An observer can write records directly to disk for a later index layer. For PCM the offsets advance by 80 samples; for MP3 they advance by one frame. Bind records to the algorithm (`ALGORITHM` or `MP3_ALGORITHM`) and complete local rendition identity. Records remain provisional until finish succeeds, and a failed or cancelled scan must never mark an index complete. Matching anchors alone cannot authenticate cached records. There is no cache replay or resume API, so untrusted cache state cannot bypass whole-input scanning.

## Limits and memory

- PCM: at most 24 hours, retaining one 16000-byte audio ring.
- MP3: at most 512 MiB and 24 hours; combined leading/trailing metadata at most 16 MiB. Metadata bodies are skipped without allocation. The maximum frame is 1441 bytes; eight anchor frames plus one pending frame and a 128-byte raw tail allocate at most 13097 payload bytes. The tail preserves batch parity when the final 128 bytes start with `TAG` inside a frame or leading tag.
- Both: at most 1024 manifest segments and 2048 requested digest entries. Match state and a validated manifest copy are independent of recording length. Caller input buffers, callbacks, cache output, and decoder buffers have separate memory costs.

PCM's stream-duration cap also applies to unannotated tails. The in-memory PCM resolver historically limits resolved boundaries rather than total input length; the incremental API deliberately rejects a longer whole input instead of weakening uniqueness by stopping its scan.

## Tests and benchmark

`cargo test --locked --test stream` covers batch parity, random and one-byte chunking, supported MP3 frame formats, metadata, truncated input, late duplicates, absent insertions, overlap/order, progress/index records, cancellation, expected lengths, and extended simulated duration. Unit tests exercise limit boundaries by setting counters near their caps rather than allocating full-day inputs. A maximum-frame regression checks allocated capacities with eight retained frames and a partial ninth through repeated buffer recycling.

Run the multi-hour benchmark with:

```sh
cargo test --locked --release --test stream multi_hour_streaming_benchmark -- --ignored --nocapture
```

`SOUNDSKIP_STREAM_BENCH_HOURS` accepts 2 through 8; the default is 4. The benchmark generates fixed-sized nonmusic synthetic blocks, retains no recording, hashes every exact window against a nonempty manifest, finds a late anchor, and asserts interval correctness and buffer bounds. MP3 filler uses 128 kbps frames at 44100 Hz and stays within 512 MiB. Four hours processes:

| Input | Raw input bytes | SHA-256 windows | Retained/allocated audio bound | Elapsed, local release run |
| --- | ---: | ---: | ---: | ---: |
| PCM | 230400000 | 1439901 | 16000 bytes | 18.479 s |
| MP3 | 229872060 | 551243 | 13097 bytes | 1.548 s |

These are matcher timings on one local Linux aarch64 machine (Rust 1.98.1), excluding compilation. They exclude decoding, network, disk output, and process-wide memory measurement. Frame payloads are synthetic envelopes accepted by the parser, not a decoder benchmark or evidence about real podcast accuracy. No audio files or external media are used.
