#!/usr/bin/env python3
"""Generate nonmusic PCM noise and parser-only MPEG frame envelopes for FFI tests."""
import pathlib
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
