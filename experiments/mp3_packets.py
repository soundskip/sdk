#!/usr/bin/env python3
"""Offline packet-identity experiment; no SDK or protocol integration."""

import json
import struct
import subprocess
import tempfile
from dataclasses import dataclass
from fractions import Fraction
from pathlib import Path

RATE = 44100
ANCHOR = 8


def run(*args, data=None):
    return subprocess.run(args, input=data, stdout=subprocess.PIPE,
                          check=True, timeout=30).stdout


@dataclass(frozen=True)
class Packet:
    digest: str
    start: Fraction
    duration: Fraction
    pos: int
    size: int


def probe(path):
    info = json.loads(run(
        "ffprobe", "-v", "error", "-select_streams", "a:0", "-show_packets",
        "-show_streams", "-show_entries",
        "packet=pts,duration,pos,size,data_hash:stream=time_base",
        "-show_data_hash", "sha256", "-of", "json", str(path)))
    tick = Fraction(info["streams"][0]["time_base"])
    packets = [Packet(p["data_hash"], int(p["pts"]) * tick,
                      int(p["duration"]) * tick, int(p["pos"]), int(p["size"]))
               for p in info["packets"]]
    assert packets and packets[0].start == 0
    assert all(p.duration > 0 for p in packets)
    assert all(a.start + a.duration == b.start
               for a, b in zip(packets, packets[1:]))
    return packets


def noise(seconds, seed):
    samples = []
    for _ in range(round(seconds * RATE)):
        seed ^= (seed << 13) & 0xffffffff
        seed ^= seed >> 17
        seed ^= (seed << 5) & 0xffffffff
        samples.append((seed >> 18) - 8192)
    return struct.pack(f"<{len(samples)}h", *samples)


def encode(path, pcm=None, source=None):
    inputs = ["-i", str(source)] if source else [
        "-f", "s16le", "-ar", str(RATE), "-ac", "1", "-i", "pipe:0"]
    # Reservoir-free frames avoid introducing cross-frame dependencies at splices.
    run("ffmpeg", "-nostdin", "-v", "error", "-y", *inputs, "-map", "0:a:0",
        "-c:a", "libmp3lame", "-b:a", "128k", "-reservoir", "0",
        "-write_xing", "0", "-id3v2_version", "0", str(path), data=pcm)
    return probe(path)


def hashes(packets):
    return tuple(p.digest for p in packets)


def resolve(anchors, packets):
    sequence = hashes(packets)
    hits = [[i for i in range(len(sequence) - ANCHOR + 1)
             if sequence[i:i + ANCHOR] == anchor] for anchor in anchors]
    if any(len(found) != 1 for found in hits):
        return None
    left, right = hits[0][0] + ANCHOR, hits[1][0]
    if left > right:
        return None
    return packets[left - 1].start + packets[left - 1].duration, packets[right].start


def milliseconds(value):
    return f"{float(value * 1000):.3f}"


def main():
    if not __debug__:
        raise SystemExit("Run without -O or PYTHONOPTIMIZE to enable benchmark assertions.")
    print(run("ffmpeg", "-version").decode().splitlines()[0])
    with tempfile.TemporaryDirectory(prefix="soundskip-mp3-") as directory:
        root = Path(directory)
        parts = {}
        for name, seconds, seed in [
            ("prefix-ref", 1.0, 11), ("before", 2.0, 22),
            ("ad-ref", 1.1, 33), ("after", 2.0, 44),
            ("prefix-short", 0.35, 11), ("prefix-long", 1.65, 11),
            ("prefix-longest", 3.1, 11), ("ad-short", 0.45, 55),
            ("ad-long", 2.2, 55),
        ]:
            pcm = noise(seconds, seed)
            path = root / f"{name}.mp3"
            packets = encode(path, pcm=pcm)
            data = path.read_bytes()
            frames = b"".join(data[p.pos:p.pos + p.size] for p in packets)
            parts[name] = (pcm, frames, packets)
        parts["empty"] = (b"", b"", [])

        def splice(name, names):
            path = root / f"{name}.mp3"
            path.write_bytes(b"".join(parts[n][1] for n in names))
            packets = probe(path)
            assert hashes(packets) == tuple(
                p.digest for n in names for p in parts[n][2])
            return path, packets

        reference = ["prefix-ref", "before", "ad-ref", "after"]
        ref_path, ref = splice("reference", reference)
        start = sum(len(parts[n][2]) for n in reference[:2])
        end = start + len(parts["ad-ref"][2])
        anchors = (hashes(ref[start - ANCHOR:start]), hashes(ref[end:end + ANCHOR]))
        marked = (ref[start].start, ref[end].start)
        assert resolve(anchors, ref) == marked
        print("reference media ms:", *(milliseconds(t) for t in marked))
        print("prefix/ad input ms | splice media interval ms | independent encode")
        matches = empty = abstentions = 0
        for prefix in ("prefix-short", "prefix-long", "prefix-longest"):
            for ad in ("empty", "ad-short", "ad-long"):
                names = [prefix, "before", ad, "after"]
                _, packets = splice("listener", names)
                boundary = sum(len(parts[n][2]) for n in names[:2])
                gap = len(parts[ad][2])
                expected = (packets[boundary].start, packets[boundary + gap].start)
                actual = resolve(anchors, packets)
                assert actual == expected, (names, actual, expected)
                assert actual[0] != marked[0]
                assert actual[1] - actual[0] != marked[1] - marked[0]
                matches += 1
                empty += actual[0] == actual[1]
                independent = encode(root / "independent.mp3", pcm=b"".join(
                    parts[n][0] for n in names))
                assert resolve(anchors, independent) is None, names
                abstentions += 1
                durations = [len(parts[n][0]) * 1000 // (2 * RATE) for n in (prefix, ad)]
                print(f"{durations[0]:4}/{durations[1]:4} | "
                      f"{milliseconds(actual[0])}..{milliseconds(actual[1])} | abstain")

        reencoded = encode(root / "reencoded.mp3", source=ref_path)
        assert resolve(anchors, reencoded) is None
        for name, names in [
            ("missing", ["prefix-short", "ad-long", "after"]),
            ("repeated", ["before", "before", "ad-long", "after"]),
            ("reversed", ["after", "ad-long", "before"]),
        ]:
            _, packets = splice(name, names)
            assert resolve(anchors, packets) is None, name
        print(f"PASS: {matches}/9 exact transfers ({empty} empty, no skip); "
              f"{abstentions}/9 independent encodes abstained; "
              "lossy re-encode + missing/repeated/reversed controls abstained")


if __name__ == "__main__":
    main()
