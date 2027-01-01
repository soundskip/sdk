"""Experimental envelope matching on normalized local WAVs; never a wire algorithm."""

import array
import math
import sys
import wave

HOP_MS = 20
WINDOW = 50
MIN_CORRELATION = 0.96
MIN_MARGIN = 0.08


def fingerprint(path):
    with wave.open(str(path), "rb") as audio:
        if (audio.getnchannels(), audio.getsampwidth(), audio.getframerate()) != (1, 2, 8000):
            raise ValueError("acoustic input must be mono signed 16-bit 8 kHz WAV")
        if audio.getnframes() > 8000 * 3600:
            raise ValueError("acoustic prototype limited to one hour")
        samples = array.array("h", audio.readframes(audio.getnframes()))
    if sys.byteorder != "little":
        samples.byteswap()
    hop = 160
    return [math.log1p(math.sqrt(sum(x * x for x in samples[i:i + hop]) / hop))
            for i in range(0, len(samples) - hop + 1, hop)]


def unit(values):
    mean = sum(values) / len(values)
    centered = [v - mean for v in values]
    norm = math.sqrt(sum(v * v for v in centered))
    if norm < 0.3 or mean < math.log1p(30):
        return None
    return [v / norm for v in centered]


def locate(anchor, features):
    query = unit(anchor)
    if query is None:
        return None, {"reason": "low-information anchor"}
    scored = []
    for index in range(len(features) - len(anchor) + 1):
        candidate = unit(features[index:index + len(anchor)])
        if candidate is not None:
            scored.append((sum(a * b for a, b in zip(query, candidate)), index))
    if not scored:
        return None, {"reason": "no informative candidates"}
    best, index = max(scored)
    # Adjacent hops are one location, not independent evidence of ambiguity.
    runner = max((score for score, i in scored if abs(i - index) > WINDOW // 2), default=-1)
    evidence = {"correlation": best, "runnerUp": runner, "margin": best - runner}
    if best < MIN_CORRELATION or best - runner < MIN_MARGIN:
        return None, dict(evidence, reason="weak or ambiguous anchor")
    return index, evidence


def mark(features, interval):
    start, end = interval
    if start % HOP_MS or end % HOP_MS or start < 1000 or end <= start:
        raise ValueError("acoustic marks need 20 ms grid and one-second context")
    left, right = start // HOP_MS, end // HOP_MS
    if right + WINDOW > len(features):
        raise ValueError("acoustic mark lacks following context")
    return features[left - WINDOW:left], features[right:right + WINDOW]


def resolve(features, anchors):
    found = []
    evidence = []
    for before, after in anchors:
        left, le = locate(before, features)
        right, re = locate(after, features)
        evidence.append({"before": le, "after": re})
        if left is None or right is None:
            return [], "abstain", evidence
        start, end = (left + WINDOW) * HOP_MS, right * HOP_MS
        if start >= end or (found and start < found[-1][1]):
            return [], "abstain", evidence
        found.append([start, end])
    return found, "resolved", evidence
