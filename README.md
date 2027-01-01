# Soundskip

Rust SDK and CLI for locating sponsor breaks in a listener’s copy of a podcast.

Players can share annotations even when inserted ads shift the timeline.
Soundskip matches the audio on each side of a break locally, without changing
the feed or sending audio to a server. **Treat every interval as a candidate.**
An editor can replace an ad with a story and leave both boundaries intact.

## Quick start

From this checkout with stable Rust and Cargo, generate two synthetic episodes
and transfer a mark from one to the other:

```sh
cargo run --locked --example make_demo -- target/demo
cargo run --locked -- mark target/demo/reference.wav \
  --episode demo --start-ms 2000 --end-ms 4000 > target/demo/annotations.json
cargo run --locked -- resolve target/demo/listener.wav \
  --episode demo --annotations target/demo/annotations.json
```

The two-second reference break starts earlier and lasts 700 ms in the listener’s copy:

```json
{"version":0,"episodeKey":"demo","segments":[{"category":"sponsor","startMs":1500,"endMs":2200}]}
```

The CLI reads local files. This example uses [v0 PCM](https://github.com/soundskip/protocol/blob/main/SPEC.md).
For v1, see [episode identity and native MP3 marking](docs/native-mp3.md).

## Player integration

Run the [Rust example](examples/player_local.rs) to compare exact and acoustic
matches on the same generated WAV:

```sh
cargo run --locked --features player --example player_local
```

[The player API](docs/player.md) combines the [metadata client](docs/client.md)
with [local decoding](docs/media.md) for supported WAV, MP3, AAC and M4A files.
Supply your own transport or add the `http` feature for native HTTPS. The default
build needs neither networking nor a general-purpose decoder.

- [Exact streaming](docs/stream.md) processes PCM samples or raw MP3 frames as
  they arrive. Finish only after verifying the stream is complete. A later
  duplicate can invalidate an earlier match.
- [Acoustic matching](docs/acoustic.md) can recognize re-encoded audio. It uses
  a separate local document, never a fallback for a failed v1 lookup or match.
  A [private fingerprint cache](docs/cache.md) lets players reuse local scans.
- [Known variants](docs/variants.md) let you compare several previously marked
  ads at the same break. A new replacement still needs its own evidence.
- [Experimental alignment](docs/alignment.md) checks modest speed changes and
  drift on complete recordings up to ten minutes long. It can check a preroll
  or postroll with one side of the surrounding audio missing. It trims uncertain
  edges rather than extending a proposal into the show.

## Other languages

Build the bindings from this checkout. Each guide includes a runnable consumer:

- [Swift and Kotlin](bindings/mobile/README.md) for local files on Apple and Android platforms
- [TypeScript and JavaScript](bindings/web/README.md) for WebAssembly in browsers and Node.js
- [C](bindings/native/README.md) and [Dart](bindings/dart/README.md) for exact PCM and MP3 matching

## Matching limits

In [2,200 simulations](experiments/results-rust.md), the default acoustic policy
returned no wrong candidates and abstained 1,400 times. It required evidence
inside the break, so it missed all 200 cases with replacement ads. Easy-case
recall was 400/600, below the 95% target. These results describe generated audio,
not accuracy on podcasts.

The [variant and alignment experiments](experiments/results-p45.md) test ads
that someone has already marked. Neither profile identifies an unseen ad.
Short changes can escape detection, and the alignment profile keeps a filtered
copy of the marked audio in memory. Keep it private. A match is a suggestion
for review, never permission to skip.

Run `cargo test --locked --all-features` for the Rust suite. See
[offline benchmarks](experiments/README.md) and
[server interoperability](docs/interoperability.md) for the codec and
cross-repository checks.

## License

Unless noted otherwise, this repository is licensed under either
[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option. Dependencies
and other Soundskip repositories have their own licenses.
