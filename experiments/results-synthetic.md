# Synthetic result snapshot

The local run evaluated generated amplitude-modulated noise only. No real paired
podcasts or human listening labels were available. These outcomes test the
experiment's behavior and do not estimate real-world accuracy.

The suite contains 14 normalized WAV cases and 8 encoded-frame MP3 cases.
Each case ran three times in a fresh worker, with Python 3.11.18 on Linux aarch64
and FFmpeg 9.0.2. The native CLI was a debug build, SHA-256
`0efada42f65afcdca4509126887308de3c197dcf2b63eae470b024cf6694739c`.
A separate-target `cargo build --offline --locked` reproduced the same binary
hash. The snapshot recorded 31 passing tests against that fresh executable;
that historical count includes tests no longer shipped in this checkout.
Use [the run commands](README.md) to build this checkout and reproduce decisions;
binary hashes and timings depend on the toolchain and environment. Native debug
timings are not release-performance measurements.

## Outcomes

Counts below are per unique case; repeats produced the same decisions.

| Backend | Evaluated | Unsupported | Abstentions | Wrong skips | Editorial loss |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native exact CLI | 22 | 0 | 12 | 2 | 2045 ms |
| Acoustic prototype | 14 | 8 | 8 | 1 | 1000 ms |

Both wrong-skip fixtures deliberately place editorial audio inside a gap with
unchanged anchors. Native PCM and acoustic lose 1000 ms; native encoded MP3 loses
1045 ms on its distinct frame clock. The tests assert these failures so a future
change cannot hide them behind a success rate.

Native exact matching abstained on both independent WAV-to-MP3-to-WAV encodes.
Acoustic matching recovered their `[6000,9000)` and `[6600,9600)` intervals with
zero measured grid boundary error. Reencoded duplicate and unrelated recordings
abstained on both backends. Clean missing, duplicate, reversed and silent cases
also abstained. Native empty breaks resolved successfully with no skips; acoustic
empty breaks abstained. Native unchanged and raw-frame-shifted positive cases
had zero boundary error. MP3 time labels refer to encoded frame boundaries,
not decoded player positions.

## Costs

Medians across three repeats of all supported cases in each clock group:

| Measurement | Native WAV | Native MP3 | Acoustic WAV |
| --- | ---: | ---: | ---: |
| Reference fingerprint extraction | included in mark | included in mark | 11.85 ms |
| Local fingerprint extraction | included in resolve | included in resolve | 11.79 ms |
| Mark | 32.77 ms | 39.58 ms | 0.018 ms |
| Resolve/search | 536.98 ms | 39.15 ms | 21.57 ms |
| Worker peak RSS | 22,740,992 bytes | 22,740,992 bytes | 23,265,280 bytes |
| Largest native child peak RSS | 22,740,992 bytes | 22,740,992 bytes | not applicable |

Maximum acoustic worker RSS was 23,789,568 bytes. Native timing includes CLI
startup and exact indexing; acoustic search excludes feature extraction. RSS
includes process-launch overhead and can retain fork-inherited high-water values,
so it does not isolate native heap use. Inputs span 12 to 30 seconds of noise.
No hour-scale or production-capacity claim follows from these numbers.

The JSON reports produced by [the run commands](README.md) retain per-case
hashes, timing, feature sizes, abstentions, editorial loss, coverage, unmatched
intervals, and signed boundary errors. [Metric definitions](benchmark.md) explain
what the measurements include. Keep generated audio and full reports outside Git.
