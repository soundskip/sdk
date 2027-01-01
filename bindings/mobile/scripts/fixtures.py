#!/usr/bin/env python3
"""Generate nonmusic noise, local encodings, and parser-only MPEG frame envelopes."""
import math
import os
import pathlib
import subprocess
import struct
import sys
import wave

root = pathlib.Path(sys.argv[1])
root.mkdir(parents=True, exist_ok=True)
state = 1
samples = []
for _ in range(40_000):
    state = (state * 1_664_525 + 1_013_904_223) & 0xFFFF_FFFF
    samples.append((state >> 16) - 32_768)


def wav(name, values):
    with wave.open(str(root / name), "wb") as output:
        output.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
        output.writeframes(struct.pack(f"<{len(values)}h", *values))


wav("reference.wav", samples)
wav("listener.wav", [42] * 3200 + samples)
frames = []
for index in range(80):
    frame = bytearray(417)
    frame[:4] = bytes([0xFF, 0xFB, 0x90, 0])
    for offset in range(4, 417):
        frame[offset] = (index * 31 + offset * 7) & 255
    frames.append(bytes(frame))
reference = b"".join(frames)
(root / "reference.mp3").write_bytes(reference)
prefix = []
for index in range(4):
    frame = bytearray(417)
    frame[:4] = bytes([0xFF, 0xFB, 0x90, 0])
    frame[4:] = bytes([200 + index]) * 413
    prefix.append(bytes(frame))
(root / "listener.mp3").write_bytes(b"".join(prefix) + reference)
(root / "duplicate.mp3").write_bytes(reference + reference)


def colored_noise(seed, count):
    state = seed
    smooth = previous = 0.0
    values = []
    for index in range(count):
        state ^= (state << 13) & 0xFFFF_FFFF_FFFF_FFFF
        state ^= state >> 7
        state ^= (state << 17) & 0xFFFF_FFFF_FFFF_FFFF
        signed = state & 0xFFFF_FFFF
        if signed >= 0x8000_0000:
            signed -= 0x1_0000_0000
        white = signed / 0x7FFF_FFFF
        t = index / 8000
        pole = 0.25 + 0.65 * math.sin(t * 1.73) ** 2
        smooth = pole * smooth + (1 - pole) * white
        high = white - previous
        previous = white
        values.append(int((0.55 * smooth + 0.2 * math.sin(t * 2.91) ** 2 * high) * 18000))
    return values


colored = colored_noise(123, 12 * 8000)
wav("colored.wav", colored)
unknown = colored.copy()
unknown[32019:64043] = colored_noise(567, 32024)
wav("unknown.wav", unknown)
wav("repeated.wav", colored + colored)
for name, arguments in [
    ("normalized.wav", ["-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"]),
    ("normalized.mp3", ["-ar", "44100", "-ac", "2", "-c:a", "libmp3lame", "-b:a", "128k", "-write_xing", "0"]),
    ("normalized.aac", ["-ar", "8000", "-ac", "1", "-c:a", "aac", "-b:a", "32k"]),
    ("normalized.m4a", ["-ar", "48000", "-ac", "2", "-c:a", "aac", "-b:a", "128k"]),
]:
    subprocess.run([
        os.environ.get("SOUNDSKIP_FFMPEG", "ffmpeg"), "-v", "error", "-nostdin", "-y",
        "-i", str(root / "colored.wav"), *arguments, str(root / name),
    ], check=True)
truncated = (root / "normalized.m4a").read_bytes()
(root / "truncated.m4a").write_bytes(truncated[:len(truncated) // 2])
