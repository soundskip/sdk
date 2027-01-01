# Playback proposals from local files

Enable `player` to combine the metadata client, local decoder, and bounded exact
and acoustic matchers. `player = ["client", "media"]` adds no native HTTP backend;
add `http` or supply a `client::Transport`. Audio stays local. A successful result
is a proposal with an explicit clock, never permission to skip or publish.

## Exact public v1 workflow

`identify` derives keys from exact public publisher strings. Exclude private
feeds yourself: a hash does not hide a guessable identifier. `Api::lookup` fetches
a fresh manifest; `Api::find_segments` also scans a complete local file.

```rust,no_run
# #[cfg(feature = "player")]
# fn example<T: soundskip::client::Transport>(client: soundskip::client::Client<T>) -> Result<(), soundskip::player::Error> {
use soundskip::player::{Api, Context, FileOptions, PodcastKind, identify};

let identity = identify(PodcastKind::Guid, "public-podcast-guid", "episode-guid")?;
let mut api = Api::new(client);
let mut context = Context::default();
let result = api.find_segments(
    "authorized-local-recording.m4a",
    &identity.episode_key,
    &FileOptions::default(),
    &mut context,
)?;
if let Some(proposal) = result {
    println!("{:?}: {:?}", proposal.clock, proposal.resolution.segments);
}
# Ok(())
# }
```

A 404 returns `None` without opening the file. Invalid responses, missing or
ambiguous anchors, cancellation, decoding failures, and incomplete inputs return
errors. These errors are final; the facade never retries with acoustic matching
or server reference timestamps. An empty manifest still scans the file before
returning an empty result. `Api::client_mut` exposes explicit metadata writes and
client configuration; facade methods initiate no writes.

`resolve_file(path, key, manifest, options, context)` performs the same exact scan
without networking. The manifest's algorithm selects the matcher:

| Public v1 algorithm | Input processing | Result clock |
| --- | --- | --- |
| `pcm8k-sha256-v0` | Decode supported WAV, MP3, AAC/ADTS, or M4A; normalize to mono i16 at 8000 Hz | `DecodedPcm8000Hz` |
| `mp3-frames-sha256-v1` | Scan raw MPEG-1 Layer III frames without decoding | `EncodedMp3Frames` |

`mark_normalized_file(path, key, start_ms, end_ms, options, context)` creates a
public v1 PCM manifest, using strict v1 identity and the existing generic PCM
algorithm. It captures two one-second anchors while scanning the complete file;
it does not retain the episode. Mark times use the decoded PCM clock, fall on a
10 ms grid, and need one second of context before and after the interval.

PCM exact matching requires identical normalized samples. Re-reading the same
AAC/M4A file works; re-encoding it usually does not. Decoder changes can also
change samples. The v1 tag describes PCM hashing, not a cross-codec identity or
a new wire-level normalization promise. Keep decoder/normalization provenance
locally. Exact outside anchors cannot identify editorial changes inside their
gap; treat the returned intervals as candidates, even when both boundaries match.

For raw MP3 marking use `mp3::mark` or `mp3::mark_frames` with `Mp3Audio`. The
facade uses `Mp3StreamResolver` for bounded resolution and requires
`Completeness::CallerVerifiedComplete`. Encoded frame validation cannot detect
removal of a suffix at a valid frame boundary. Decoder-specific limits in
`FileOptions::decode` apply to decoded paths; the raw path uses its input-byte
budget and the exact resolver's fixed format and 24-hour limits.

## Re-encoded audio with a local acoustic profile

Acoustic matching is a separate, explicit workflow. Its documents are local
extensions, not public v1 annotations. Neither `Api` nor `resolve_file` selects it
automatically. Use `Policy::default()` to require independent inside evidence.

```rust,no_run
# #[cfg(feature = "player")]
# fn example() -> Result<(), soundskip::player::Error> {
use soundskip::{acoustic::Policy, player::{self, Context, FileOptions}};

let options = FileOptions::default();
let mut context = Context::default();
let profile = player::mark_acoustic_file(
    "authorized-source.wav", 32_019, 64_043, true, &options, &mut context,
)?;
let result = player::resolve_acoustic_file(
    "authorized-reencoded.m4a", profile, Policy::default(), &options, &mut context,
)?;
println!("{:?}", result.resolution);
# Ok(())
# }
```

Mark boundaries and acoustic results use decoded 8000 Hz sample offsets. The
`true` mark argument includes inside evidence; omitting it normally withholds
the proposal under the default policy. `resolution` retains boundary and inside
scores, gap classification, and any withholding reason. Scores are local rules,
not probabilities. Outside context needs roughly 2.056 seconds on each side.
Inside evidence supports about 312 ms through 120 seconds. See
[acoustic.md](acoustic.md) for exact bounds and validation rules.

A unique outside match with unknown or changed inside content yields no interval
by default. Explicitly setting `require_known_inside: false` returns boundary-only
proposals that retain `gap: Unknown`. The editorial-between-anchors blind spot
remains: spectral similarity cannot prove an ad's editorial role or exclude
short or spectral-preserving edits. Real-podcast accuracy is unmeasured.

## Completion, trust, and clocks

Every workflow scans to completion before returning a manifest or resolution.
Progress events expose no candidate intervals. A repetition near EOF can make an
earlier exact or acoustic anchor ambiguous. Errors invalidate all provisional
work; there is no partial result or checkpoint resume API.

`FileOptions::default()` uses `Completeness::RequireDeclaredDuration`. It rejects
`media::EndStatus::UnverifiedEof`, including ordinary ADTS and MP3 paths whose
demuxers cannot distinguish a clean ending from a partial final packet. After
independently verifying the whole intended recording, callers may choose
`Completeness::CallerVerifiedComplete`. That assertion permits unknown-duration
EOF; it does not repair a truncated recording. Declared-duration shortfalls and
decoder errors still fail. A declared duration is a structural check, not proof
of authenticity or a complete intended episode. Do not accept untrusted container
metadata or a shortened, rewritten file as independent completeness evidence.

Decoded time starts at the first decoder output frame. Encoder priming and final
padding remain; M4A edit lists and playback trims are not applied. Dividing sample
offsets by 8000 gives decoded seconds. Exact `Resolution` uses milliseconds in
its wrapper's `clock`; raw MP3 milliseconds come from encoded frame duration.
Map either clock explicitly to your player's playback positions before presenting
actionable controls. They are not interchangeable.

For nonseekable or application-managed streams, compose `media::decode_reader`
with `stream::PcmStreamResolver` or `acoustic::{Fingerprinter, Scanner}` directly.
Feed every block, discard state on any error, and only finish after successful
decoding and independent input-completeness checks. Tail-metadata M4A may need a
seekable reader or file. `stream::StreamEnd::Complete` is a caller assertion;
never infer it from a match. See [media.md](media.md) for container restrictions.

## Cancellation and resource bounds

`Context` accepts a borrowed `AtomicBool` cancellation flag and a progress
callback returning `ControlFlow::Break(())` to cancel. Events distinguish network,
opened source, decoded progress, and exact progress. Decoded progress includes
normalized output samples. Raw MP3 progress reports encoded audio units. The
`FileOptions::decode.cancellation` token also stops file processing.

Cancellation is cooperative between network operations, file reads, packets, and
PCM blocks. It cannot interrupt blocked I/O; configure a client timeout and run
blocking work off the playback thread. Callbacks are synchronous; avoid blocking
them. Default decoder budgets allow 1 GiB of reads and 24 hours of normalized
samples. Resolvers and markers retain anchor-sized state rather than complete
audio. Container tables and metadata allocations still depend on the input;
Symphonia is not a memory sandbox. Apply process limits to untrusted media.

Local acoustic profiles and restored feature caches require trusted provenance:
validation checks structure, not authenticity. The facade decodes local audio
rather than trusting remote fingerprints. Persistent cache integration is not
part of this API.

## Runnable example and checks

The example generates a temporary deterministic nonmusic WAV and executes both
standalone workflows without network requests:

```sh
cargo run --locked --features player --example player_local
cargo test --locked --features player --test player
cargo test --locked --all-features --test player
```

With local FFmpeg available, run the generated AAC/M4A and MP3 checks:

```sh
cargo test --locked --all-features --test player -- --ignored
```

Set `SOUNDSKIP_FFMPEG` to select the executable. Tests cover the full local
mark/decode/resolve path, normalized PCM v1 consistency, AAC priming offsets,
48 kHz stereo M4A downmixing and resampling, re-encoded exact refusal, default
acoustic inside checks, truncation after the
anchors, cancellation, limits, and a real loopback metadata lookup followed by
withdrawal. The fixtures contain generated noise, not downloaded recordings.
