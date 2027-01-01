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

The selected subset comprises 10 unchanged FLAC utterances, 77.845 seconds total,
from speaker 6930, chapter 75918, *Ten Years Later*, "11 - Night". Source filenames
have gaps and archive order is not narrative order. The preparation report
verified local hashes, FLAC decoding and embedded PCM checksums; it did not
verify a complete source archive checksum or conduct a human listening audit.
No additional network request or media acquisition occurs in this experiment.
The committed [selection manifest](librispeech-test-clean.json) records exact
filenames, archive-relative paths, sizes and SHA-256 digests. The
[attribution notice](speech-attribution.md) describes source rights and derived
modifications. No audio or third-party license text is committed or published;
the SDK license does not relicense LibriSpeech.

## Reproduction

Install Python 3.11+, Rust with Cargo, and local FFmpeg/ffprobe with libmp3lame.
Build the native CLI from this SDK checkout. Use only existing authorized local
LibriSpeech test-clean files; the generator performs no downloads. Set
`SPEECH_SOURCE` to your corpus root (containing `LibriSpeech/test-clean`),
`LibriSpeech` directory, `test-clean` directory, or a flat directory of the
selected FLACs. All ten files in the committed manifest must match their sizes
and hashes. No local `manifest.json` or custom notice is required; retain
the original corpus license and notices with your source copy.

The selected filename suffixes are `0000`, `0002`, `0003`, `0004`, `0005`, `0006`,
`0007`, `0010`, `0011`, `0015`, each prefixed `6930-75918-` and suffixed `.flac`.
Other files in your corpus are ignored. From the SDK root, choose a new empty
output directory:

```sh
cargo build --locked
SPEECH_SOURCE=/path/to/your/LibriSpeech/test-clean
python3 experiments/speech_fixtures.py "$SPEECH_SOURCE" /tmp/soundskip-speech-fixtures
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend native --cli target/debug/soundskip \
  --repeats 3 --output /tmp/soundskip-speech-native.json
python3 experiments/benchmark.py run /tmp/soundskip-speech-fixtures/suite.json \
  --backend acoustic --repeats 3 --output /tmp/soundskip-speech-acoustic.json
SOUNDSKIP_BENCH_SPEECH="$SPEECH_SOURCE" \
  SOUNDSKIP_BENCH_CLI="$PWD/target/debug/soundskip" \
  SOUNDSKIP_BENCH_FFMPEG=1 \
  python3 -m unittest discover -s experiments -p 'test_*.py' -v
```

The generator verifies selected file hashes before creating output, copies the
committed manifest and attribution notice, and records modifications beside the
derived media outside Git. It records the manifest digest in each generated suite;
local preparation manifests are ignored. Repeated generation with the same tools
produces identical fixture/provenance bytes; different FFmpeg builds can change
encoded bytes and matching outcomes. Cargo supports `--offline` with cached dependencies.
It normalizes each utterance separately to mono 8 kHz signed 16-bit PCM, sorts
source filenames, concatenates them, and takes the first 15 seconds. Reference
speech comes from `6930-75918-0000.flac` (0..3505 ms), `0002` (0..5025 ms), and
`0003` (0..6470 ms). Separate utterances supply the added prefix, short substitute
and editorial edit. `speech-provenance.json` records exact original/normalized
sample ranges, source hashes, clip selections, every edit/frame range, codec
settings, generator/helper hashes, and the copied attribution notice.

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

The timing snapshot used Python 3.11.18, FFmpeg/ffprobe 9.0.2, and the native
debug executable identified in [the noise snapshot](results-synthetic.md).
A reproduction using this SDK and the committed selection manifest passed all
42 core/provider/speech tests with codec/native/speech integration enabled,
including byte-identical repeated fixture generation. That check used only the
selected FLACs in a standard test-clean directory layout, without local metadata.
Three fresh-worker repeats reproduced the decisions below; the timing table
retains the original snapshot measurements. Counts below are per unique case,
not summed across repeats.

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
available. Reproduce full per-case JSON reports locally with the commands above;
they contain file hashes, feature costs, boundary errors, unmatched intervals,
sponsor coverage and loss.

## Limits

One speaker/book chapter and hand-selected edit points cannot establish podcast
accuracy or a safe automatic-skipping threshold. Exact raw-frame matches test
byte preservation in deliberately constructed files. Re-encoding tests only the
chosen local codec settings; acoustic matching remains an explicit prototype,
not a retry policy after arbitrary native errors. Empty-gap behavior tests the
controlled omission recipe, not an actual provider's no-fill behavior.
