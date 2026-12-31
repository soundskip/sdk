# Controlled speech splice evaluation

These fixtures derive from an authorized local LibriSpeech subset. They are
controlled splices and encodings, not observed provider-inserted ads, real
sponsor detections, or naturally occurring no-fill renditions. The labeled
"sponsor" interval is an artificial test designation on audiobook speech.
Construction labels have provenance `controlled-splice`; they are neither human
listening labels nor provider assertions.

## Source and attribution

Source: [OpenSLR SLR12, LibriSpeech](https://www.openslr.org/12/), test-clean.
LibriSpeech copyright 2014 Vassil Panayotov, prepared with assistance from Daniel
Povey. Paper: Vassil Panayotov, Guoguo Chen, Daniel Povey, and Sanjeev Khudanpur,
ICASSP 2015. License: [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
The underlying recordings derive from LibriVox public-domain audiobook readings.

The supplied subset comprises 10 unchanged FLAC utterances, 77.845 seconds total,
from speaker 6930, chapter 75918, *Ten Years Later*, "11 - Night". Source filenames
have gaps and archive order is not narrative order. The preparation report
verified local hashes, FLAC decoding and embedded PCM checksums; it did not
verify a complete source archive checksum or conduct a human listening audit.
No additional network request or media acquisition occurs in this experiment.
The original source manifest and notices remain in the authorized corpus folder.
No audio is committed or published.

## Reproduction

Install Python 3.11+, local FFmpeg/ffprobe with libmp3lame, and build the native
experimental SDK CLI offline from the matching/ready SDK source using a separate
target directory. The experiments-only checkout retains v0 Rust sources and
cannot build this CLI. Use an existing authorized local subset containing the
original `manifest.json`, `NOTICE.md`,
`LICENSE.TXT`, and the selected FLAC files:

```sh
python3 experiments/speech_fixtures.py /path/to/local-librispeech-subset /tmp/soundskip-speech-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend native --cli /tmp/soundskip-bench-target/debug/soundskip \
  --repeats 3 --output /tmp/soundskip-speech-native.json
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend acoustic --repeats 3 --output /tmp/soundskip-speech-acoustic.json
SOUNDSKIP_BENCH_SPEECH=/path/to/local-librispeech-subset \
  SOUNDSKIP_BENCH_CLI=/tmp/soundskip-bench-target/debug/soundskip \
  SOUNDSKIP_BENCH_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_*.py' -v
```

The generator verifies supplied file hashes before use and keeps source notices,
modification records and derived media in scratch. The source manifest SHA-256 is
`28f736d359bc4d5d95ab71da941029123cdca98d0c4672cae6f28eaa5abeb0e0`.
It normalizes each utterance separately to mono 8 kHz signed 16-bit PCM, sorts
source filenames, concatenates them, and takes the first 15 seconds. Reference
speech comes from `6930-75918-0000.flac` (0..3505 ms), `0002` (0..5025 ms), and
`0003` (0..6470 ms). Separate utterances supply the added prefix, short substitute
and editorial edit. `speech-provenance.json` records exact original/normalized
sample ranges, source hashes, clip selections, every edit/frame range, codec
settings, generator/helper hashes, and copied source notices.

WAV cases designate reference `[6000,9000)` ms as the controlled substitute
interval. MP3 cases use frame boundaries 230..345, encoded at 44.1 kHz with
libmp3lame 96 kb/s, reservoir disabled and Xing disabled for raw-frame fixtures.
An independent 64 kb/s MP3 encoding from the same reference WAV verifies the
same frame count/rate but changes raw-frame bytes. Roundtrip WAV cases use Xing
to preserve gapless decode trimming. Upsampling the 16 kHz source does not create
a real publisher delivery. Normalized WAV labels
and raw encoded MP3 labels use different clocks, as described in
[the benchmark contract](benchmark.md).

## Measured outcomes

The local run used Python 3.11.18, FFmpeg/ffprobe 9.0.2, and the native debug
executable identified in [the noise snapshot](results-synthetic.md). All 40
core/provider/speech tests passed with codec/native/speech integration enabled.
They also passed against a separate-target offline rebuild with another local
Rust toolchain, binary SHA-256
`1635856058c6b3d46d60f7839cd4592da6a66b83360f3fc6c7df6eb96fcb623c`;
timings below use the original snapshot binary rather than combining builds.
Each speech case ran three times in a fresh worker; decisions repeated exactly.
Counts below are per unique case, not summed across repeats.

| Backend | Evaluated | Unsupported | Abstentions | Wrong skips | Editorial loss |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native exact CLI | 21 | 0 | 11 | 2 | 2045 ms |
| Acoustic prototype | 12 | 9 | 6 | 1 | 1000 ms |

Frame-preserving identical, prefix-shifted and short-gap MP3 cases resolved with
zero signed boundary error on the encoded frame clock. Native WAV positives also
had zero boundary error. Both controlled no-fill cases resolved with no native
skip; acoustic WAV no-fill abstained with no skip. Native exact matching abstained
on actual MP3-roundtripped WAV speech and the independently encoded 64 kb/s MP3
rendition. Acoustic matching recovered both the unshifted `[6000,9000)` and
shifted `[6600,9600)` intervals with zero measured
20 ms grid boundary error and no editorial loss. Reencoded duplicate/unrelated
speech abstained on both backends; edited/missing and repeated anchors also
abstained.

The deliberate editorial-inside-gap fixtures still produced wrong skips: native
and acoustic WAV each lost 1000 ms; native MP3 lost 1045 ms. Unchanged surrounding
anchors cannot establish the contents of a gap. These failures remain explicit
test assertions, not excluded cases or evidence of sponsor detection.

Medians over three repeats of supported cases in each group:

| Measurement | Native WAV | Native MP3 | Acoustic WAV |
| --- | ---: | ---: | ---: |
| Reference fingerprint extraction | included in mark | included in mark | 11.76 ms |
| Local fingerprint extraction | included in resolve | included in resolve | 11.68 ms |
| Mark | 32.46 ms | 39.18 ms | 0.017 ms |
| Resolve/search | 536.19 ms | 38.94 ms | 23.11 ms |
| Worker peak RSS | 22,216,704 bytes | 22,200,320 bytes | 22,740,992 bytes |
| Largest native child peak RSS | 22,216,704 bytes | 22,200,320 bytes | not applicable |

These are small local debug runs; see [measurement definitions](benchmark.md)
for process-launch/RSS caveats and differences between native end-to-end timing
and acoustic feature/search stages. No native heap-only or hash-only profile was
available. Full per-case JSON reports remain scratch-only and contain file hashes,
feature costs, boundary errors, unmatched intervals, sponsor coverage and loss.

## Limits

One speaker/book chapter and hand-selected edit points cannot establish podcast
accuracy or a safe automatic-skipping threshold. Exact raw-frame matches test
byte preservation in deliberately constructed files. Re-encoding tests only the
chosen local codec settings; acoustic matching remains an explicit prototype,
not a retry policy after arbitrary native errors. Empty-gap behavior tests the
controlled omission recipe, not an actual provider's no-fill behavior.
