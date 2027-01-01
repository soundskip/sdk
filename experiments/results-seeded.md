# Seeded simulation snapshot

The envelope prototype fails the editorial-loss gate. All reported intervals
remain candidates, and these noise simulations do not estimate podcast accuracy.

Runs used seed `20260404`, Python 3.11.18, Linux aarch64, FFmpeg 9.0.2, and the
unchanged envelope backend SHA-256
`3b95a864aed612b3efc4c38705813c3447819325219feef033c53a4d9e00ac8a`.
Comprehensive covered 100 cases in each of 22 families, including one hour-long
rendition; smoke covered two per family with 60-second long cases. Both enabled
independent reference/local MP3 encodes.

| Measurement | Comprehensive | Final smoke |
| --- | ---: | ---: |
| Requested / measured cases | 2200 / 2200 | 44 / 44 |
| Errors | 1 codec timeout | 0 |
| Abstentions | 1100 | 22 |
| Fully correct easy cases | 600 / 600 | 12 / 12 |
| Negative cases with candidates | 0 | 0 |
| Wrong candidates | 200 | 4 |
| Editorial loss | 116980 ms | 2720 ms |
| Missed sponsor audio | 840804 ms | 14777 ms |
| P95 absolute matched boundary error | 0 ms | 0 ms |
| P95 matcher duration | 161.58 ms | 86.56 ms |
| Long-case maximum matcher duration | 11421.66 ms | 183.01 ms |
| Whole-run wall time | 450.24 s | 3.18 s |
| Process high-water RSS | 198918144 bytes | 30113792 bytes |

Full editorial replacements and editorial inserted between unchanged anchors
caused the wrong candidates, 100 each in comprehensive. Zero boundary error on
matched intervals does not undo those losses or account for unmatched truth;
the missed sponsor totals include abstentions. Both profiles exit 1 because
zero-editorial-loss and zero-wrong-candidate gates fail.

The comprehensive run retained a reference-encoding timeout at case index 782,
seed `102158482`, as an `error`, making its no-error gate fail too. A previous
comprehensive run measured all 2,200 cases without an error in 273.77 seconds,
with the same 200 wrong candidates and 116980 ms editorial loss. These are
separate runs, not a report assembled by replacing a failed row. Host load and
codec startup time affect the costs.

The timed-out case replayed successfully with the final harness:

```sh
python3 experiments/simulation.py --start-index 782 --cases 1 --ffmpeg \
  --output /tmp/soundskip-codec-replay.json
```

It resolved with zero editorial loss, zero missed sponsor audio, and zero
boundary error in 369.46 ms total wall time. A one-case replay still fails
full-family and easy-case coverage gates; it is not a passing comprehensive run.

The comprehensive source hash was
`1612c0ae0135a509ac9c9f51a838243a100ac956bf5dc1677f1b6b25b4700f5e`;
the harness-unchanged gate passed. Replay/configuration recording and separation
of failed generation time from matcher time followed that run. Its timeout
row's old `resolveMs` therefore includes codec generation and is not a valid
matcher-only maximum. PCM recipes and envelope matching did not change. The
final smoke/replay source hash was
`a7ba5077629b22f9e66a838c51ff64f34339b8f22b41d4e2c8cf575f133fe72c`.
Full JSON reports and generated audio remain outside Git.

The final checkout passed all 27 Python tests with native/codec integration
enabled, both ignored Rust FFmpeg tests, the normal Rust test suite, formatting,
and Clippy with warnings denied. These checks exercise metric failures as well
as successful resolutions. No automatic skipping or external data collection
is part of the experiment.
