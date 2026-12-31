#!/usr/bin/env python3
"""Import local JSON as provider assertions, never as human labels or skip rules."""

import argparse
from decimal import Decimal, DecimalException
import hashlib
import json
from pathlib import Path
import re
import stat

MAX_SOURCE_BYTES = 4 * 1024 * 1024
MAX_RECORDS = 10000
MAX_TIMESTAMP_MS = (1 << 53) - 1


class ProviderInputError(ValueError):
    """The local source or explicit mapping cannot be imported safely."""


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ProviderInputError(f"duplicate JSON key: {key!r}")
        result[key] = value
    return result


def _reject_constant(value):
    raise ProviderInputError(f"non-finite JSON number: {value}")


def _tokens(pointer):
    if not isinstance(pointer, str) or (pointer and not pointer.startswith("/")):
        raise ProviderInputError("field paths must be JSON pointers (empty or beginning with /)")
    if not pointer:
        return []
    tokens = pointer[1:].split("/")
    if any(re.search(r"~(?![01])", token) for token in tokens):
        raise ProviderInputError(f"invalid JSON pointer escape: {pointer!r}")
    return [token.replace("~1", "/").replace("~0", "~") for token in tokens]


def _lookup(document, pointer):
    value = document
    for token in _tokens(pointer):
        if isinstance(value, dict) and token in value:
            value = value[token]
        elif isinstance(value, list) and re.fullmatch(r"0|[1-9][0-9]*", token):
            if len(token) > len(str(len(value))):
                raise ProviderInputError(f"missing JSON pointer: {pointer!r}")
            index = int(token)
            if index >= len(value):
                raise ProviderInputError(f"missing JSON pointer: {pointer!r}")
            value = value[index]
        else:
            raise ProviderInputError(f"missing JSON pointer: {pointer!r}")
    return value


def _milliseconds(value, unit):
    if isinstance(value, bool) or not isinstance(value, (int, Decimal)):
        raise ProviderInputError("timestamps must be JSON numbers, not strings or booleans")
    number = Decimal(value)
    # A bound before scaling also rejects hostile exponents without allocating huge integers.
    if not number.is_finite() or number < 0 or number > MAX_TIMESTAMP_MS:
        raise ProviderInputError("timestamp is outside the supported nonnegative range")
    if number == 0:
        return 0
    sign, digits, exponent = number.as_tuple()
    milliseconds = Decimal((sign, digits, exponent + (3 if unit == "s" else 0)))
    if milliseconds != milliseconds.to_integral_value() or milliseconds > MAX_TIMESTAMP_MS:
        raise ProviderInputError("timestamps must resolve to whole milliseconds within the safe integer range")
    return int(milliseconds)


def _required_text(value, field):
    if not isinstance(value, str) or not value.strip():
        raise ProviderInputError(f"{field} must be a nonempty string")
    return value


def load_provider_assertions(path, *, provider, artifact_id, records_pointer,
                             start_pointer, end_pointer, label_pointer, unit):
    """Read one local JSON file using caller-supplied pointers and explicit ms/s units.

    The provider and artifact ID are caller assertions. The returned source text
    may contain private metadata; keep it local. Any malformed record rejects
    the entire import rather than silently changing the evidence set.
    """
    _required_text(provider, "provider")
    _required_text(artifact_id, "artifact_id")
    if unit not in ("ms", "s"):
        raise ProviderInputError("unit must be explicitly set to ms or s")
    mapping = dict(records_pointer=records_pointer, start_pointer=start_pointer,
                   end_pointer=end_pointer, label_pointer=label_pointer, unit=unit)
    for pointer in (records_pointer, start_pointer, end_pointer, label_pointer):
        _tokens(pointer)
    name = str(path)
    source_path = Path(path)
    if ":" in name[len(source_path.drive):] or name.startswith(("//", "\\\\")):
        raise ProviderInputError("only local filesystem paths are accepted; URLs are forbidden")
    if source_path.suffix.lower() != ".json":
        raise ProviderInputError("source must be an explicitly local .json file, never media")
    try:
        if not stat.S_ISREG(source_path.stat().st_mode):
            raise ProviderInputError("source must be a regular JSON file")
        with source_path.open("rb") as source:
            raw = source.read(MAX_SOURCE_BYTES + 1)
        if len(raw) > MAX_SOURCE_BYTES:
            raise ProviderInputError("source exceeds the 4 MiB limit")
        text = raw.decode("utf-8")
        document = json.loads(text, object_pairs_hook=_unique_object,
                              parse_float=Decimal, parse_constant=_reject_constant)
    except (OSError, UnicodeError, ValueError, DecimalException, RecursionError) as error:
        raise ProviderInputError(f"cannot read local JSON: {error}") from error
    records = _lookup(document, records_pointer)
    if not isinstance(records, list) or len(records) > MAX_RECORDS:
        raise ProviderInputError("records pointer must select an array of at most 10000 records")
    assertions = []
    for index, record in enumerate(records):
        try:
            if not isinstance(record, dict):
                raise ProviderInputError("each provider record must be an object")
            start = _milliseconds(_lookup(record, start_pointer), unit)
            end = _milliseconds(_lookup(record, end_pointer), unit)
            if end <= start:
                raise ProviderInputError("asserted end must be greater than asserted start")
            label = _required_text(_lookup(record, label_pointer), "asserted label")
        except ProviderInputError as error:
            raise ProviderInputError(f"record {index}: {error}") from error
        assertions.append({
            "source_pointer": f"{records_pointer}/{index}",
            "asserted_start_ms": start,
            "asserted_end_ms": end,
            "asserted_label": label,
        })
    return {
        "schema": "soundskip-provider-assertions-v1",
        "evidence_type": "provider_assertion",
        "authoritative": False,
        "provider": provider,
        "artifact_id": artifact_id,
        "artifact_match": "unverified",
        "source": {"path": str(source_path.resolve()),
                   "sha256": hashlib.sha256(raw).hexdigest(),
                   "json_text": text, "mapping": mapping},
        "assertions": assertions,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", help="local .json file only; URLs and media are rejected")
    parser.add_argument("--provider", required=True)
    parser.add_argument("--artifact-id", required=True)
    parser.add_argument("--records-pointer", required=True)
    parser.add_argument("--start-pointer", required=True)
    parser.add_argument("--end-pointer", required=True)
    parser.add_argument("--label-pointer", required=True)
    parser.add_argument("--unit", required=True, choices=("ms", "s"))
    args = vars(parser.parse_args(argv))
    try:
        result = load_provider_assertions(args.pop("source"), **args)
    except ProviderInputError as error:
        parser.error(str(error))
    print(json.dumps(result, ensure_ascii=True, allow_nan=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
