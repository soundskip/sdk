# Offline provider metadata

`providers.py` imports an explicitly local JSON file as non-authoritative provider
assertions. Omny and ART19 adapters retain observed insertion positions in their
source clock. A generic adapter accepts explicitly mapped intervals. Neither
mode fetches URLs, inspects media, creates skip rules, or writes benchmark human
labels.

## Provider support and evidence

This assessment checks previously saved public JSON and first-party research
offline. The links below cite those sources; this follow-up made no network
requests and opened no audio or waveforms. The observations establish useful
metadata shapes, not a complete or stable provider API contract.

### Omny

The saved [Omny clip metadata](https://api.omny.fm/orgs/e73c998e-6e60-432f-8610-ae210140c5b1/clips/ce344d4e-5833-4ce4-8de3-b5210133792a)
and three other saved clip responses contain a top-level `AdMarkers` array of
objects with `Offset`, `AdMarkerType`, and `MaxNumberOfAds`. Observed types include `PreRoll`,
`MidRoll`, and `PostRoll`; offsets use `HH:mm:ss` with optional seven-digit
fractions. `Monetization` separately contains roll flags and `MidRolls` offsets.
These are concrete insertion-marker assertions worth importing for local review.

[Triton's marker export documentation](https://help.tritondigital.com/docs/ad-marker-csv-export-format)
describes `MaxNumberOfAds` as a maximum. Its
[DAI documentation](https://help.tritondigital.com/docs/advertising-on-podcasts-in-omny-studio)
allows variable creative lengths and no-fill, and its
[chapter documentation](https://help.tritondigital.com/docs/adding-chapter-markers-to-your-podcast)
warns that insertion can misalign RSS chapter times with delivered audio.
An offset and maximum count therefore supply no served break duration or end.
The adapter retains `AdMarkers` offsets verbatim, including sub-millisecond
precision; it never uses `DurationSeconds` or `Monetization` to fill gaps.

### ART19

The saved [ART19 episode metadata](https://rss.art19.com/episodes/39df0eb5-3db5-4fe8-baae-177a9fbdc3c3.json)
contains top-level `ad_pods`, each with `start_position`, `ads`, and `id`. The
observed response includes an empty pod at numeric zero, populated pods at
numeric positions, and a populated pod with `start_position: null`. Ads contain
`segments` with their own `duration` and media URLs; `content` separately holds
the episode media and duration. This supports importing pod-position assertions,
but does not establish that the response describes a locally downloaded RSS MP3.

The ART19 adapter retains numeric positions as exact decimal text, leaves null
unspecified, and preserves empty pods. The reviewed sample alone does not
establish the numeric clock's units or its relation to a stitched download, so
the output marks units and playback alignment unverified. It does not classify
null as post-roll, substitute `content.duration`, sum segment durations, or follow
media/tracking URLs. Metadata for one response is no guarantee of fill in a
different playback session.

Provider assertions remain separate from human truth. The importer cannot
verify provider identity or alignment with a local playback artifact. Human
review must produce separate labels through the benchmark's human-label
workflow; never copy adapter output into that label set.

## Insertion-marker input

Python 3.9 or later and the standard library suffice. These are invented,
sanitized fixtures with the observed field shapes, not copied provider records:

```json
{"AdMarkers": [{"Offset": "00:00:42.1234567", "MaxNumberOfAds": 2, "AdMarkerType": "MidRoll"}]}
```

```json
{"ad_pods": [{"id": "synthetic-pod", "start_position": 42.01230, "ads": []}]}
```

Save either fixture in a local `metadata.json`, then select its provider:

```sh
python3 experiments/providers.py /absolute/path/to/metadata.json \
  --provider omny --artifact-id 'operator-selected-local-artifact' --markers
```

Use `--provider art19` for the second shape. The importable API is
`load_provider_markers(path, *, provider, artifact_id)` with provider explicitly
`omny` or `art19`. Missing marker arrays fail instead of falling back to other
fields. Generic mapping flags cannot be combined with `--markers`.

The local output schema is `soundskip-provider-markers-v1`. It contains `markers`
with source pointers and `asserted_position`, plus Omny's verbatim
`asserted_marker_type`. `source_clock` names the provider field and marks playback
alignment `unverified`. Omny offsets remain strings; ART19 numbers become decimal
strings without rounding, and null remains null. The complete source text
retains the original number spelling and all other fields. No normalized start,
end, duration, or label is emitted. Unknown Omny types, duplicates, and source
order remain intact. Unsupported offsets outside `HH:mm:ss` with optional one
to seven fractional digits fail. Empty arrays establish no absence of ads.

## Generic interval input

The generic adapter requires an explicit mapping. The example below describes
an invented local fixture, **not an Omny or ART19 format**:

```json
{"records": [{"start": 1.001, "end": 3.5, "kind": "provider-asserted-ad"}]}
```

Save that fixture as a local `metadata.json`, then run from the checkout root:

```sh
python3 experiments/providers.py /absolute/path/to/metadata.json \
  --provider 'synthetic fixture' --artifact-id 'operator-selected-local-artifact' \
  --records-pointer /records --start-pointer /start --end-pointer /end \
  --label-pointer /kind --unit s
```

The command writes a JSON evidence envelope to stdout only. The importable API is
`load_provider_assertions(path, *, provider, artifact_id, records_pointer,
start_pointer, end_pointer, label_pointer, unit)` in `experiments/providers.py`.
It raises `ProviderInputError` on invalid input.

- The records pointer selects an array of objects. Other pointers select fields
  relative to each record. JSON pointer escaping supports `~0` for `~` and `~1`
  for `/`. An empty records pointer selects a root array; array indices use
  canonical nonnegative integers.
- Units must be explicitly `ms` or `s`. JSON numbers must resolve exactly to
  nonnegative whole milliseconds at most `2^53 - 1`; strings, booleans, and
  sub-millisecond precision fail. End must exceed start. No timebase, duration,
  episode-length, or playback alignment inference occurs.
- Labels must be nonempty strings and remain verbatim. Unknown labels,
  overlapping records, and duplicates remain in source order. Empty input means
  no assertions imported, without establishing an ad-free artifact.
- One invalid record rejects the complete import. Duplicate JSON object keys,
  non-finite numbers, malformed UTF-8/JSON, oversized files, and arrays exceeding
  10,000 records fail. The source limit is 4 MiB.

## Provenance and boundaries

Both output modes identify evidence as `provider_assertion`, set `authoritative`
to `false`, and mark the caller-supplied artifact association as `unverified`.
They retain the resolved source path, SHA-256 of the original bytes, complete
source JSON text, field mapping, and each record's source pointer. The file and
record limits and JSON validation above apply to both modes.
The SHA-256 identifies local bytes; it does not authenticate their origin.
Generic interval times use `asserted_start_ms` and `asserted_end_ms`, and labels
use `asserted_label`. Both envelope schemas are local experiment formats, not
public Soundskip protocol extensions.

Paths must name regular `.json` files. URI schemes, URL inputs, UNC/network path
syntax, and media filenames are rejected. URL strings inside metadata remain
inert source text. The adapter has no network client, subprocess, or media
reader. Local filesystem paths can still refer to mounted network storage; the
operator must choose a local filesystem. A `.json` suffix cannot prove contents
are metadata; JSON parsing must succeed before any assertions are emitted.

Complete source retention can include credentials, signed URLs, or private
metadata. Keep input and output local, review them before sharing, and do not
publish them or redistribute provider data without permission. This experiment
includes only synthetic tests of the observed shapes; it makes no provider-wide
compatibility or accuracy claim. No benchmark integration or automatic promotion
exists.

## Tests

```sh
python3 -m unittest experiments.test_providers -v
```

Tests use temporary synthetic JSON files, including rejected media/URL path
strings. They perform no network access and open no media.
