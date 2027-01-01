# LibriSpeech benchmark source attribution

LibriSpeech ASR corpus, copyright 2014 Vassil Panayotov, prepared with assistance
from Daniel Povey. Paper: Vassil Panayotov, Guoguo Chen, Daniel Povey, and Sanjeev
Khudanpur, "LibriSpeech: an ASR corpus based on public domain audio books",
ICASSP 2015.

Source: [OpenSLR SLR12](https://www.openslr.org/12/), test-clean.
Corpus license: [Creative Commons Attribution 4.0 International](https://creativecommons.org/licenses/by/4.0/).
The underlying recordings derive from LibriVox public-domain audiobook readings.
No endorsement is implied.

The benchmark selects ten unchanged FLAC files from speaker 6930, chapter 75918,
*Ten Years Later*, "11 - Night". The committed selection manifest records filenames,
archive-relative paths, sizes and SHA-256 digests. It contains no audio or license
text. Keep the corpus's original license and notices with your existing files.
The repository's MIT OR Apache-2.0 license does not relicense the source corpus.

Generated fixtures are modified material: separate utterances are resampled to
mono 8 kHz signed 16-bit PCM, truncated, concatenated, spliced, and locally MP3
encoded/decoded. `speech-provenance.json` records the exact source intervals and
transformations. The designated sponsor intervals are controlled test labels on
read speech, not real advertisements or human listening labels.

Use only your existing authorized local copy; these tools never download media.
Keep generated audio and reports outside Git. If you share derivatives under the
corpus license, retain attribution, the license link and modification records,
and review applicable rights first. This benchmark does not authorize publishing
private podcast data or community contributions.
