"""Generate deterministic nonmusic fixtures in a caller-owned scratch directory."""

import array
import hashlib
import json
import random
import platform
import subprocess
import sys
import wave
from pathlib import Path

RATE = 8000
EPISODE = "a" * 64


def noise(ms, seed):
    rng = random.Random(seed)
    samples = array.array("h")
    for _ in range(ms // 20):
        amplitude = rng.randrange(100, 12000)
        samples.extend(rng.randrange(-amplitude, amplitude + 1) for _ in range(160))
    return samples


def write_wav(path, samples):
    data = array.array("h", samples)
    if sys.byteorder != "little":
        data.byteswap()
    with wave.open(str(path), "wb") as output:
        output.setparams((1, 2, RATE, 0, "NONE", "not compressed"))
        output.writeframes(data.tobytes())


def command(args):
    return subprocess.run(args, check=True, capture_output=True, timeout=60).stdout


def transcode(source, output, *, xing=True):
    command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(source),
             "-ar", "44100", "-ac", "1", "-c:a", "libmp3lame", "-b:a", "96k",
             "-reservoir", "0", "-write_xing", str(int(xing)),
             "-id3v2_version", "0", str(output)])


def digest(path):
    with Path(path).open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def file_ref(path, root):
    return {"path": str(path.relative_to(root)), "sha256": digest(path)}


def generate(root, include_mp3=True):
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    design = json.loads(Path(__file__).with_name("truth-design.json").read_text())
    source = noise(15000, 173)
    ref = root / "reference.wav"
    write_wav(ref, source)
    left, right = 6000 * 8, 9000 * 8
    prefix = noise(600, 57)
    variants = {
        "identical": source,
        "prefix-shift": prefix + source,
        "short-ad": source[:left] + noise(1800, 92) + source[right:],
        "empty-break": source[:left] + source[right:],
        "editorial-in-gap": source[:7000 * 8] + noise(1000, 105) + source[8000 * 8:],
        "anchor-edit": source[:5000 * 8] + noise(1000, 18) + source[left:],
        "duplicate": source + source,
        "reversed": source[right:] + source[left:right] + source[:left],
        "unrelated": noise(15000, 191),
        "silence": array.array("h", [0]) * len(source),
    }
    cases = []
    for label in design["cases"]:
        name = label["recipe"]
        if name.startswith("reencoded") and not include_mp3:
            continue
        path = root / (name + ".wav")
        if name.startswith("reencoded"):
            originals = {"reencoded": ref, "reencoded-shift": root / "prefix-shift.wav",
                         "reencoded-duplicate": root / "duplicate.wav", "reencoded-unrelated": root / "unrelated.wav"}
            original = originals[name]
            encoded = root / (name + ".mp3")
            transcode(original, encoded)
            command(["ffmpeg", "-nostdin", "-v", "error", "-y", "-i", str(encoded),
                     "-ar", "8000", "-ac", "1", "-c:a", "pcm_s16le", str(path)])
        else:
            write_wav(path, variants[name])
        cases.append({"id": name, "clock": "decoded-pcm-ms", "format": "wav",
                      "reference": file_ref(ref, root), "local": file_ref(path, root),
                      "marks": [{"startMs": 6000, "endMs": 9000}],
                      "truth": {k: label[k] for k in ("durationMs", "sponsor", "editorial", "emptyBreaks")},
                      "tags": [name], "provenance": design["provenance"]})
    if include_mp3:
        cases.extend(mp3_cases(root, ref, design["provenance"]))
    suite = {"schemaVersion": 1, "episodeKey": EPISODE,
             "generation": {"python": platform.python_version(), "generatorSha256": digest(Path(__file__)),
                            "truthDesignSha256": digest(Path(__file__).with_name("truth-design.json")),
                            "ffmpegVersion": command(["ffmpeg", "-version"]).decode().splitlines()[0] if include_mp3 else None},
             "authorization": {"kind": "generated-nonmusic", "attested": True,
                               "note": "Deterministic amplitude-modulated noise only; no private media or downloads."},
             "cases": cases}
    path = root / "suite.json"
    path.write_text(json.dumps(suite, indent=2) + "\n")
    return path


def mp3_cases(root, wav, provenance):
    encoded = root / "reference-frames.mp3"
    transcode(wav, encoded, xing=False)
    packets = json.loads(command(["ffprobe", "-v", "error", "-select_streams", "a:0",
                                  "-show_packets", "-show_entries", "packet=pos,size",
                                  "-of", "json", str(encoded)]))["packets"]
    data = encoded.read_bytes()
    frames = [data[int(p["pos"]):int(p["pos"]) + int(p["size"])] for p in packets]
    if len(frames) < 400 or b"".join(frames) != data:
        raise ValueError("expected metadata-free complete MPEG-1 Layer III frames")
    before, ad, after = frames[:230], frames[230:345], frames[345:]
    clock = lambda i: i * 1152 * 1000 // 44100
    recipes = [
        ("mp3-identical", frames, [[230, 345]], []),
        ("mp3-prefix-shift", frames[:23] + frames, [[253, 368]], []),
        ("mp3-short-ad", before + ad[:45] + after, [[230, 275]], []),
        ("mp3-empty", before + after, [], [230]),
        ("mp3-editorial-in-gap", frames, [[230, 260], [300, 345]], []),
        ("mp3-duplicate", frames + frames, [[230, 345], [len(frames) + 230, len(frames) + 345]], []),
        ("mp3-reversed", after + ad + before, [], []),
        ("mp3-anchor-edit", before[:222] + ad[:8] + ad + after, [[230, 345]], []),
    ]
    cases = []
    for name, local_frames, sponsors, empty in recipes:
        path = root / (name + ".mp3")
        path.write_bytes(b"".join(local_frames))
        spans = [[clock(a), clock(b)] for a, b in sponsors]
        duration = clock(len(local_frames))
        editorial, cursor = [], 0
        for a, b in spans:
            if a > cursor:
                editorial.append([cursor, a])
            cursor = b
        if cursor < duration:
            editorial.append([cursor, duration])
        cases.append({"id": name, "clock": "mp3-encoded-frame-ms", "format": "mp3",
                      "reference": file_ref(encoded, root), "local": file_ref(path, root),
                      "marks": [{"startFrame": 230, "endFrame": 345}],
                      "truth": {"durationMs": duration, "sponsor": spans,
                                "editorial": editorial, "emptyBreaks": [clock(i) for i in empty]},
                      "tags": [name], "provenance": provenance})
    return cases
