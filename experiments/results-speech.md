# Historical controlled speech snapshot

This page preserves measurements from an earlier local speech-splice experiment.
Its source recordings, selection data, generator, and tests are not part of the
active suite. The current [simulation workflow](README.md) requires no external
speech dataset. These historical measurements are not results of that workflow
and cannot be reproduced with the current generated fixtures.

The earlier experiment used authorized local audiobook speech: 10 utterances,
77.845 seconds in total, from one speaker and one book chapter. It constructed
paired renditions by splicing and encoding those recordings. The labeled
"sponsor" interval was an artificial test designation, not a detected sponsor.
Labels came from the construction recipe rather than independent listening.
These outcomes do not estimate podcast accuracy.

## Historical setup

The reference used the first 15 seconds of separately normalized, concatenated
utterances at mono 8 kHz signed 16-bit PCM. Separate utterances supplied a prefix,
short replacement, and editorial edit. WAV cases designated `[6000,9000)` ms as
the controlled replacement interval. MP3 cases used frame boundaries 230..345,
encoded at 44.1 kHz with libmp3lame at 96 kb/s, reservoir disabled and Xing disabled
for raw-frame fixtures. A separate 64 kb/s encoding changed raw-frame bytes.
Roundtrip WAV cases used Xing to preserve gapless decode trimming. Normalized
WAV labels and encoded MP3 labels used the distinct clocks described in
[the benchmark contract](benchmark.md).

The timing snapshot used Python 3.11.18, FFmpeg/ffprobe 9.0.2, and the native debug
executable identified in [the noise snapshot](results-synthetic.md). The original
report recorded three fresh-worker repeats with the same decisions. Counts below
are per unique case rather than summed across repeats. No new speech run was
performed for the current simulation workflow.

## Measured outcomes

| Backend | Evaluated | Unsupported | Abstentions | Wrong skips | Editorial loss |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native exact CLI | 21 | 0 | 11 | 2 | 2045 ms |
| Acoustic prototype | 12 | 9 | 6 | 1 | 1000 ms |

Frame-preserving identical, prefix-shifted, and short-gap MP3 cases resolved with
zero signed boundary error on the encoded frame clock. Native WAV positives also
had zero boundary error. Both controlled empty-gap cases resolved with no native
skip; acoustic WAV empty-gap matching abstained. Native exact matching abstained
on MP3-roundtripped WAV speech and the independently encoded 64 kb/s MP3 rendition.
Acoustic matching recovered the unshifted `[6000,9000)` and shifted `[6600,9600)`
intervals with zero measured 20 ms grid boundary error and no editorial loss.
Reencoded duplicate and unrelated speech abstained on both backends; edited,
missing, and repeated anchors also abstained.

The deliberate editorial-inside-gap fixtures produced wrong skips: native and
acoustic WAV each lost 1000 ms; native MP3 lost 1045 ms. Unchanged surrounding
anchors did not establish the contents of a gap. The historical tests asserted
these failures rather than excluding them or treating them as sponsor detection.

Medians over three repeats of supported cases in each group:

| Measurement | Native WAV | Native MP3 | Acoustic WAV |
| --- | ---: | ---: | ---: |
| Reference fingerprint extraction | included in mark | included in mark | 11.76 ms |
| Local fingerprint extraction | included in resolve | included in resolve | 11.68 ms |
| Mark | 32.46 ms | 39.18 ms | 0.017 ms |
| Resolve/search | 536.19 ms | 38.94 ms | 23.11 ms |
| Worker peak RSS | 22,216,704 bytes | 22,200,320 bytes | 22,740,992 bytes |
| Largest native child peak RSS | 22,216,704 bytes | 22,200,320 bytes | not applicable |

These were small local debug runs. [Measurement definitions](benchmark.md)
explain process-launch/RSS caveats and the difference between native end-to-end
timing and acoustic feature/search stages. No native heap-only or hash-only
profile was available.

## Limits

One speaker, one book chapter, and hand-selected edits cannot establish podcast
accuracy or a safe automatic-skipping threshold. Exact raw-frame matches tested
byte preservation in deliberately constructed files. Re-encoding tested only
the chosen local codec settings. Acoustic matching was an explicit prototype,
not a retry policy after arbitrary native errors. Empty gaps came from a
controlled omission recipe rather than observed ad delivery.
