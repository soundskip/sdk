# Offline provider metadata

`providers.py` imports an explicitly local JSON file as non-authoritative provider
assertions. It cannot fetch URLs, inspect media, create skip rules, or write
benchmark human labels. Use it only when the operator already has a JSON export
and understands the export's timestamp semantics.

## Provider support and evidence

The inspected local experiment code and protocol `SPEC.md` supplied no Omny or
ART19 JSON schema or representative provider export. No external sources were
consulted. Omny and ART19 are possible caller-supplied provider names here;
this experiment makes no claim about their current APIs, metadata availability,
field names, export permissions, or advertising markers. No official provider
schema is implemented or inferred.

The adapter requires an explicit mapping of fields in the supplied document.
Provider assertions remain distinct from human truth even when a provider calls
a marker an ad. A marker could describe an insertion opportunity, a scheduled
break, or a different rendition. The importer cannot establish those meanings,
verify the provider's identity, or establish that a timestamp applies to a local
playback artifact. Any human review must produce separate human labels through
the benchmark's human-label workflow; never copy this output into that label set.

## Local input contract

Python 3.9 or later and the standard library suffice. The example below describes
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

The output identifies its evidence as `provider_assertion`, sets `authoritative`
to `false`, and marks the caller-supplied artifact association as `unverified`.
It retains the resolved source path, SHA-256 of the original bytes, complete
source JSON text, explicit field mapping, and each record's source pointer.
The SHA-256 identifies local bytes; it does not authenticate their origin.
Normalized times use `asserted_start_ms` and `asserted_end_ms`, and labels use
`asserted_label`. The envelope name `soundskip-provider-assertions-v1` is a local
experiment format, not a public Soundskip protocol extension.

Paths must name regular `.json` files. URI schemes, URL inputs, UNC/network path
syntax, and media filenames are rejected. URL strings inside metadata remain
inert source text. The adapter has no network client, subprocess, or media
reader. Local filesystem paths can still refer to mounted network storage; the
operator must choose a local filesystem. A `.json` suffix cannot prove contents
are metadata; JSON parsing must succeed before any assertions are emitted.

Complete source retention can include credentials, signed URLs, or private
metadata. Keep input and output local, review them before sharing, and do not
publish them or redistribute provider data without permission. This experiment
includes only synthetic tests and provides no real-provider compatibility or
accuracy measurement. No benchmark integration or automatic promotion exists.

## Tests

```sh
python3 -m unittest experiments.test_providers -v
```

Tests use temporary synthetic JSON files, including rejected media/URL path
strings. They perform no network access and open no media.
