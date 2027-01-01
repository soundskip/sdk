import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createSoundskip, SoundskipError } from "../pkg/browser/index.js";
import { concat } from "../examples/synthetic.mjs";

globalThis.fetch = () => { throw new Error("network forbidden"); };
const api = createSoundskip(readFileSync(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url)));

function noise(seed, count) {
  let state = BigInt(seed);
  let smooth = 0;
  let previous = 0;
  return Int16Array.from({ length: count }, (_, i) => {
    state = BigInt.asUintN(64, state ^ (state << 13n));
    state ^= state >> 7n;
    state = BigInt.asUintN(64, state ^ (state << 17n));
    const white = Number(BigInt.asIntN(32, state)) / 2147483647;
    const t = i / 8000;
    const pole = 0.25 + 0.65 * Math.sin(t * 1.73) ** 2;
    smooth = pole * smooth + (1 - pole) * white;
    const high = white - previous;
    previous = white;
    return (0.55 * smooth + 0.2 * Math.sin(t * 2.91) ** 2 * high) * 18000;
  });
}

const source = noise(123, 96000);
const start = 32019;
const end = 64043;
const document = api.markAcousticPcm(source, start, end);
const documentJson = JSON.stringify(document);

function fails(code, fn) {
  assert.throws(fn, (error) => error instanceof SoundskipError && error.code === code);
}

test("local acoustic PCM reports sample time and distinct evidence after gain and shift", () => {
  assert.equal(document.algorithm, "soundskip-local-spectral-v1");
  assert.equal(document.version, undefined);
  const listener = concat(Int16Array, noise(991, 1237), source.map((v) => v * 0.45));
  const original = listener.slice();
  const result = api.resolveAcousticPcm(listener, documentJson);
  assert.equal(result.clock, "decoded-mono-pcm-8000hz");
  assert.equal(result.evidence, "local-spectral-anchors");
  assert.equal(result.algorithm, document.algorithm);
  assert.equal(result.version, undefined);
  assert.equal(result.gap, "known-marked-audio");
  assert.equal(result.withheld, null);
  assert.equal(result.totalSamples, listener.length);
  assert.ok(result.before.unique && result.after.unique && result.inside.unique);
  for (const evidence of [result.before, result.after, result.inside]) {
    assert.equal(typeof evidence.frame, "number");
    assert.ok(evidence.bestSimilarity >= 0.94);
    assert.ok(evidence.bestSimilarity - evidence.runnerUpSimilarity >= 0.06 - 1e-12);
  }
  assert.ok(Math.abs(result.interval.startSample - start - 1237) <= 64);
  assert.ok(Math.abs(result.interval.endSample - end - 1237) <= 64);
  assert.equal(result.interval.uncertaintySamples, 64);
  assert.deepEqual(listener, original);
});

test("acoustic extraction crosses internal chunk boundaries without losing EOF or uniqueness", () => {
  const long = concat(Int16Array, source, noise(987, 180000));
  assert.ok(long.length > 262144);
  const longDocument = api.markAcousticPcm(long, start, end);
  assert.deepEqual(longDocument, document);
  const result = api.resolveAcousticPcm(long, JSON.stringify(longDocument));
  assert.equal(result.totalSamples, long.length);
  assert.equal(result.gap, "known-marked-audio");
  assert.equal(result.interval.startSample, start);
  assert.equal(result.interval.endSample, end);
  const repeatedAfterChunk = concat(Int16Array, long, source);
  const repeated = api.resolveAcousticPcm(repeatedAfterChunk, documentJson);
  assert.equal(repeated.interval, null);
  assert.equal(repeated.withheld, "missing-or-ambiguous-boundary");
});

test("strict default withholds whole and localized replacements", () => {
  for (const [at, count] of [[start, end - start], [start + 12000, 1280]]) {
    const replacement = source.slice();
    replacement.set(noise(54321, count), at);
    const result = api.resolveAcousticPcm(replacement, documentJson);
    assert.ok(result.before.unique && result.after.unique);
    assert.equal(result.gap, "unknown");
    assert.equal(result.withheld, "unknown-gap");
    assert.equal(result.interval, null);
    const boundary = api.resolveAcousticPcm(replacement, documentJson, { requireKnownInside: false });
    assert.equal(boundary.gap, "unknown");
    assert.notEqual(boundary.interval, null);
  }
  const outsideOnly = api.markAcousticPcm(source, start, end, false);
  const result = api.resolveAcousticPcm(source, JSON.stringify(outsideOnly));
  assert.equal(result.inside, null);
  assert.equal(result.withheld, "unknown-gap");
  assert.equal(result.interval, null);
});

test("whole-listener uniqueness rejects unrelated or repeated acoustic content", () => {
  for (const listener of [noise(99, 96000), concat(Int16Array, source, source)]) {
    const result = api.resolveAcousticPcm(listener, documentJson);
    assert.equal(result.withheld, "missing-or-ambiguous-boundary");
    assert.equal(result.interval, null);
  }
  const aligned = api.markAcousticPcm(source, 32000, 64000);
  const removed = concat(Int16Array, source.subarray(0, 32000), source.subarray(64000));
  const result = api.resolveAcousticPcm(removed, JSON.stringify(aligned));
  assert.equal(result.gap, "removed");
  assert.equal(result.interval, null);
});

test("local documents cannot enter v1 and malformed documents or policies fail closed", () => {
  fails("INVALID_MANIFEST", () => api.validateManifest(documentJson));
  fails("INVALID_ACOUSTIC_DATA", () => api.resolveAcousticPcm(source, '{"version":1}'));
  fails("INVALID_ACOUSTIC_DATA", () => api.resolveAcousticPcm(source,
    documentJson.replace('{', '{"algorithm":"soundskip-local-spectral-v1",')));
  fails("INVALID_ACOUSTIC_DATA", () => api.markAcousticPcm(new Int16Array(96000), start, end));
  for (const policy of [{ minSimilarity: NaN }, { minSimilarity: 0.79 }, { minMargin: 0 }, { minMargin: Infinity }]) {
    fails("INVALID_ACOUSTIC_DATA", () => api.resolveAcousticPcm(source, documentJson, policy));
  }
  for (const policy of [null, [], { requireKnownInside: "false" }, { minMargin: "0.06" }, { typo: 1 }]) {
    fails("INVALID_ARGUMENT", () => api.resolveAcousticPcm(source, documentJson, policy));
  }
  for (const position of [-1, 0.5, NaN, Infinity, 2 ** 32]) {
    fails("INVALID_ARGUMENT", () => api.markAcousticPcm(source, position, end));
  }
  fails("INVALID_ARGUMENT", () => api.markAcousticPcm(new Uint8Array(), start, end));
  fails("INVALID_ARGUMENT", () => api.markAcousticPcm(source, start, end, "true"));
});
