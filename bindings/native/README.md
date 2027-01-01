# Soundskip native

Experimental C ABI for offline Soundskip identity and exact local annotation matching.

This independent crate reuses the Rust SDK and leaves the root build unchanged.
It returns candidate intervals, never playback commands. It accepts audio buffers
separately from annotation JSON and performs no network or filesystem I/O.

## Try it

From the SDK checkout, with stable Rust and a C compiler:

```sh
bindings/native/scripts/check.sh
```

The script runs formatting, clippy, Rust tests, and a compiled C consumer. It
prints `C ABI smoke passed (identity, PCM, MP3, ownership, errors)`.
The consumer generates synthetic PCM and MP3 frame envelopes in memory; it
does not read or play recordings. The script supports Linux and macOS.

For a build alone:

```sh
cargo build --locked --manifest-path bindings/native/Cargo.toml
```

Use [include/soundskip.h](include/soundskip.h) and the resulting
`bindings/native/target/debug/libsoundskip_native.so` on Linux
(`.dylib` on macOS, `soundskip_native.dll` on Windows). Static and Rust libraries
are also emitted. Linux arm64 is locally tested; other targets need their own
consumer and linker checks. No mobile plugin, binary bundle, or release is provided.

## Calls and ownership

The `_v1` suffix tags ABI 1, independently of the annotation protocol.
`ss_abi_version_v1()` returns 1. Identity calls return lowercase hex text;
mark calls return unchanged protocol-v1 annotation JSON. Resolve calls accept
only protocol-v1 annotations and return this local envelope:

```json
{
  "abiVersion": 1,
  "clock": "pcm-s16-mono-8000hz",
  "evidence": "exact-whole-listener-unique-anchors",
  "resolution": {"version": 1, "episodeKey": "<64 lowercase hex characters>", "segments": []}
}
```

Every operation returns an owned opaque `SsResult *`. Check
`ss_result_status_v1`, copy `ss_result_len_v1` bytes from
`ss_result_data_v1`, and call `ss_result_free_v1` exactly once, on success or
failure. Result bytes are UTF-8 without a NUL terminator. The pointer becomes
invalid at free; never free its data separately. The
[C consumer](tests/consumer.c) shows this contract without Rust or Dart.

Input storage is borrowed only for the call. Null is valid only for a zero
length. Nonempty pointers must be readable for their full lengths, with PCM
aligned for `int16_t`; callers must prevent concurrent mutation. Results have
no shared error state. A result may be read concurrently, but freeing it
requires exclusive ownership. Invalid pointers and double-free are caller UB.

Status 0 means success, 1 means an ABI argument error, 2 means a core validation
or matching failure, and 3 means a caught unwinding Rust panic. Diagnostics
are UTF-8 text rather than structured matching results. Null result accessors
return status 1, null data, and zero length; freeing null is safe. Panics do
not unwind through C under the default unwind build. OOM, explicit abort,
and builds using `panic=abort` can terminate the process.

## Audio and identity

PCM inputs contain signed 16-bit **native-endian samples**, already mono
8000 Hz, with lengths in samples. The Rust SDK hashes canonical little-endian
PCM bytes. Mark times are milliseconds on that PCM clock, on a 10 ms grid,
with a one-second anchor on each side. Both mark and resolve require globally
unique exact anchors.

MP3 inputs contain raw file bytes. Mark uses zero-based encoded frame indices
with an exclusive end and eight anchor frames on each side. Resolve reports
`mp3-encoded-frame-milliseconds`, floored from the encoded MPEG-1 Layer III
frame clock. This is not decoded playback time; MP3 marking does not decode or
validate compressed audio payloads. The SDK's restrictions, including rejection
of Xing/Info/VBRI seek headers, still apply.

Calls inspect the complete listener buffer and reject missing or ambiguous
anchors. No approximate retry occurs. Adjacent anchors yield no interval.
Exact boundaries do not identify the material between them: editorial changes
or replacement ads can occupy the same gap. Treat all intervals as candidates;
this ABI has no content verification or auto-skip policy.

Audio inputs are capped at 512 MiB each, annotations at 1 MiB, identity text at
4096 UTF-8 bytes, and keys at 64 bytes. Inputs may be copied internally; this
is a whole-buffer interface, not bounded-memory streaming. Identity uses exact
publisher GUIDs or original public feed URLs and exact episode GUIDs. Callers
must exclude private or tokenized identifiers before any later public use.
Optional file-based rendition hashing is outside this buffer-only ABI.

[Dart usage](../dart/README.md) provides per-call deterministic disposal.
