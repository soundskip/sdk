# Local acoustic cache

`cache::Cache` persists validated `acoustic::FingerprintChunk` streams in an
explicit, private directory. It saves decoding and fingerprint extraction;
`Marker` and `Scanner` still process the complete feature stream. Nothing enables
this cache by default. It makes no network requests and emits no logs.

## Usage

Hash the complete source bytes on every lookup, then rewind the same unchanged
source for decoding on a miss. The decode profile must identify the decoder,
normalizer settings, channel mix, resampler, and mono signed-i16 8000 Hz output.
Change its revision whenever those semantics change. A filename, URL, episode ID,
file size, or timestamp alone cannot establish content identity.

The host supplies `source`, `caller_private_directory`, and `decode_normalized`.
The decoder invokes its callback with bounded PCM blocks and returns success only
after complete decoding. This example uses raw i16le mono 8000 Hz input; compressed
media needs its own decode profile and decoder. Do not pass raw MP3 timestamps to
these decoded-sample mark boundaries.

```rust
use std::io::{Read, Seek};
use soundskip::{
    acoustic::{Fingerprinter, Marker, Policy, Scanner},
    cache::{Cache, CacheKey, ContentId, DecodeProfile, Limits},
};
# use std::io::Cursor;
# fn decode_normalized(
#     source: &mut impl Read,
#     mut emit: impl FnMut(&[i16]) -> Result<(), Box<dyn std::error::Error>>,
# ) -> Result<(), Box<dyn std::error::Error>> {
#     loop {
#         let mut pair = [0_u8; 2];
#         if source.read(&mut pair[..1])? == 0 { return Ok(()) }
#         source.read_exact(&mut pair[1..])?;
#         emit(&[i16::from_le_bytes(pair)])?;
#     }
# }
# fn main() -> Result<(), Box<dyn std::error::Error>> {
# let scratch = tempfile::tempdir()?;
# let caller_private_directory = scratch.path().join("features");
# let mut source = Cursor::new(Vec::<u8>::new());
let mut cache = Cache::open(caller_private_directory, Limits::default())?;
let content = ContentId::from_reader(&mut source)?;
source.rewind()?;
let profile = DecodeProfile::new("raw-i16le-mono-8000-no-conversion", 1)?;
let key = CacheKey::new(content, profile);
let mut marker = Marker::new(32_019, 64_043, true)?;

if !cache.replay(key, |chunk| marker.push(chunk))? {
    let mut writer = cache.begin(key)?;
    let mut fp = Fingerprinter::new();
    decode_normalized(&mut source, |pcm| {
        let chunk = fp.push(pcm)?;
        writer.push(&chunk)?;
        marker.push(&chunk)?;
        Ok(())
    })?;
    let terminal = fp.finish();
    writer.push(&terminal)?;
    writer.finish()?;
    marker.push(&terminal)?;
}
# // Empty input exercises persistence, but cannot form an acoustic mark.
# if source.get_ref().is_empty() { return Ok(()) }
let document = marker.finish()?;

// This example scans the same content. A different listener needs its own key.
let mut scanner = Scanner::new(document, Policy::default())?;
if !cache.replay(key, |chunk| scanner.push(chunk))? {
    // Eviction is normal. Restart the consumer and decode the listener again.
    return Err("cached features were evicted; restart from source".into());
}
let candidates = scanner.finish()?;
// Inspect candidates.clock, evidence, withholding, and interval; never auto-skip.
# let _ = candidates;
# Ok(())
# }
```

`Fingerprinter::push` accepts at most 262144 samples per block. Neither the writer
nor replay collects an episode's PCM or features. Cache errors return sanitized
categories without source names or paths. A replay miss calls no consumer. On
**any replay error**, discard that consumer; do not append fresh decoded chunks
to its partial state. Cache I/O failure can be handled by restarting without a
cache. An extraction, decode, or consumer error must not be converted to EOF.

## Validation and storage

A key includes SHA-256 of all source bytes and their length, a hashed decode
profile with its revision, the acoustic algorithm identifier, and the cache
format version. The cache stores opaque digest filenames, framed chunk JSON,
that key, and a SHA-256 checksum. It stores no media names or PCM. Hashes and
acoustic features remain sensitive local data and can reveal content equality.
They are not anonymous identifiers.

Replay verifies the entire entry before the first callback. It rejects changed
keys, obsolete formats, unknown fields, invalid acoustic features, wrong clocks,
out-of-order frames, inconsistent sample counts, missing EOF, oversized records,
truncation, checksum damage, and trailing bytes. A corrupt entry is removed and
reported as a miss. Replay checks again as it streams and withholds the terminal
chunk until the final checksum passes. Thus a damaged partial replay cannot
complete a `Marker` or `Scanner`. The checksum detects accidental damage; it does
not authenticate an entry against a malicious process with directory access.
Never import remote feature caches as source evidence.

Writes stay in `.partial` until the complete terminal chunk and checksum are
written and synced. Publication uses a same-directory rename. Replacing an entry
can briefly leave a miss, never a partially published file. Unix also syncs the
directory. Dropping a writer removes its staging file; the next open removes
staging left after a crash. An OS file lock excludes other cache handles and is
released automatically after a crash. An active reader/writer borrows the cache
handle, so only one operation uses that directory at a time. File locking needs
Rust 1.89 or newer and a filesystem supporting exclusive locks; unsupported
locking fails rather than proceeding unlocked.

## Bounds and privacy

`Limits` defaults to 256 MiB total logical file bytes, 64 MiB per entry, and 64
published entries. Staged data counts against the byte budget. Appending a chunk
reserves room for its footer before writing; a capacity error poisons the writer.
Each serialized record is capped at 2,000,000 bytes before allocation on replay.
Memory is bounded by that record and its parsed chunk, not episode duration or
the number of files. The source hasher reads at most 64 KiB at a time. Directory
scans retain one eviction candidate; bulk eviction can require repeated scans.

Opening enforces the configured budgets; access updates modification time for
least-recently-used eviction. Entry count and total-byte limits can evict entries
while writing. Per-entry overflow aborts publication. Limits count file contents,
not directory blocks, filesystem allocation, snapshots, or secure erasure. There
is no age expiry: identical source bytes under an identical profile/algorithm
remain reusable. Old decode profiles or source content have different keys.

Use a dedicated directory under a trusted parent. The cache rejects symlink
roots/files, unexpected filenames, and nonregular entries. It does not recursively
create parent directories. On Unix it creates directories as 0700 and files as
0600, and rejects existing group/other permissions. On other systems, configure a
private OS ACL yourself; the standard library cannot validate it. Do not share the
directory with untrusted processes or mutate source bytes during hashing/decoding.
Permissions and checksums are not encryption. Delete the caller-chosen directory
to remove cached entries; this does not guarantee physical secure erasure.

Cache reuse changes neither acoustic confidence nor the editorial-between-anchors
blind spot. Default inside-gap evidence and ambiguity checks still apply. Results
are local candidate intervals with a decoded PCM clock, not skip commands.
