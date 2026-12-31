# MP3 packet identity experiment

Exact compressed-packet anchors transferred a marked interval across the tested
frame-preserving splices, including empty breaks. Independently encoded files
and a lossy re-encode abstained. This is an offline feasibility test, not SDK
MP3 support, a protocol proposal, or a production accuracy/performance claim.

## Run

Requires Python 3 and `ffmpeg`/`ffprobe` on PATH, with the `libmp3lame` encoder.
From the checkout root:

```sh
python3 experiments/mp3_packets.py
```

The script uses only Python's standard library and local subprocesses. It creates
fixed-seed xorshift32 noise as mono 44.1 kHz signed 16-bit PCM, with distinct
program/ad seeds and no music or silent source segments. All generated media
lives in a temporary directory and is deleted on exit; nothing is downloaded.

## Method

Encode prefix, two-second program-before/program-after, and ad chunks separately
as 128 kbit/s MP3, with the bit reservoir and Xing/ID3 writing disabled. Assemble
reference and listener files from complete packet bytes. Assert that every
assembled packet hash equals its source hash. The reference input has a 1,000 ms
prefix and 1,100 ms ad. Mark the encoded chunk boundaries, not nominal PCM times.

Store the ordered SHA-256 hashes of eight packets immediately before and eight
immediately after the marked interval (about 209 ms per anchor). Search for each
whole sequence exactly once, require order/non-overlap, and infer the listener
interval between them. Matching uses `ffprobe -show_data_hash sha256` plus integer
packet PTS/duration and stream timebase, with exact rational arithmetic; it never
decodes audio. The lossy negative-control preparation does decode/re-encode.

Cross shorter/longer prefixes with empty/shorter/longer replacement ads. Assert
exact inferred boundaries against independently known assembly packet counts,
including zero-length intervals (no skip). Independently encode each listener's
concatenated source PCM as a separate control. Also test re-encoding the reference
MP3 and missing, repeated, and reversed anchors; each must abstain.

## Measured result

Python 3.11.18, FFmpeg/ffprobe 9.0.2 with libmp3lame, Linux aarch64:
reference media interval **3082.449..4231.837 ms**. Display rounds to 0.001 ms;
assertions compare exact fractions.

| Prefix input ms | Ad input ms | Matched media interval ms | Independent encode |
| ---: | ---: | ---: | --- |
| 350 | 0 | 2429.388..2429.388 | abstain |
| 350 | 450 | 2429.388..2925.714 | abstain |
| 350 | 2200 | 2429.388..4675.918 | abstain |
| 1650 | 0 | 3735.510..3735.510 | abstain |
| 1650 | 450 | 3735.510..4231.837 | abstain |
| 1650 | 2200 | 3735.510..5982.041 | abstain |
| 3100 | 0 | 5172.245..5172.245 | abstain |
| 3100 | 450 | 5172.245..5668.571 | abstain |
| 3100 | 2200 | 5172.245..7418.776 | abstain |

All 9 splices transferred exactly; 3 were empty. All 9 independent encodes,
the lossy re-encode, and the missing/repeated/reversed controls abstained.

## Limits

Each encoded chunk includes encoder delay and end padding; 1,100 ms of source ad
occupies about 1,149.388 ms here. MPEG-1 Layer III frames span 1,152 samples
(about 26.122 ms at 44.1 kHz). These boundaries describe the padded packet stream,
not sample-exact source edits. Packet PTS/timebase is not necessarily player
position: gapless metadata, decoder trimming, seeking, and player behavior need
separate validation. This fixture omits Xing gapless metadata and does not test
playback or audible splice quality.

The reservoir-free chunks deliberately simplify splicing. Ordinary MP3 frames
may depend on earlier reservoir data; byte-preserving cuts can still impair
playback. Whole-frame copy edits outside anchors can retain identity. Sub-frame
cuts, gain changes, resampling, or transcoding can destroy it; some encoding
settings may reproduce identical packets, so abstention is not universal to all
transcodes. Encoder versions, packetization, and metadata handling can change
results. This tiny synthetic corpus gives no real-podcast accuracy estimate.
Matching identifies preserved boundaries only; it does not establish that the
intervening audio is an ad, or that skipping it is appropriate.
