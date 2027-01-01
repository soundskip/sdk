import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import test from "node:test";
import { createSoundskip, SoundskipError } from "../pkg/browser/index.js";
import * as raw from "../pkg/browser/wasm/soundskip_web.js";
import { pcm, mp3Frames, concat } from "../examples/synthetic.mjs";

globalThis.fetch = () => { throw new Error("network forbidden"); };
const moduleBytes = readFileSync(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url));
assert.deepEqual([...moduleBytes.subarray(0, 4)], [0, 97, 115, 109]);
const api = createSoundskip(new WebAssembly.Module(moduleBytes));
const podcast = "afb1442c28eb9c47bf841d58529be175f189b075c691b84b60325fb9e63839b4";
const episode = "0d8bc7f01150e89917e8e0e4de6cc4b425cf8780e0aa27a6866a5d8eeee0ca56";
const other = "f".repeat(64);
const referencePcm = pcm(5000);
const pcmMark = api.markPcm(referencePcm, episode, 2000, 3000);
const pcmJson = JSON.stringify(pcmMark);
const referenceMp3 = mp3Frames(48);
const mp3Mark = api.markMp3Frames(referenceMp3, episode, 16, 24);
const mp3Json = JSON.stringify(mp3Mark);
const frameMs = (n) => Math.floor(n * 1152 * 1000 / 44100);

function fails(code, fn) {
  assert.throws(fn, (error) => error instanceof SoundskipError && error.code === code);
}

test("fresh instances accept all BufferSource views and reject invalid Wasm", () => {
  const script = `
    import assert from "node:assert/strict";
    import { readFileSync } from "node:fs";
    import { createSoundskip } from ${JSON.stringify(new URL("../pkg/browser/index.js", import.meta.url).href)};
    globalThis.fetch = () => { throw new Error("network forbidden"); };
    const bytes = readFileSync(new URL(${JSON.stringify(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url).href)}));
    assert.throws(() => createSoundskip(new Uint8Array()), WebAssembly.CompileError);
    const padded = new Uint8Array(bytes.length + 16);
    padded.set(bytes, 8);
    const view = process.argv[1] === "DataView"
      ? new DataView(padded.buffer, 8, bytes.length)
      : new Uint8Array(padded.buffer, 8, bytes.length);
    const api = createSoundskip(view);
    assert.equal(api.episodeKey(${JSON.stringify(podcast)}, "ep-1"), ${JSON.stringify(episode)});
  `;
  for (const view of ["DataView", "Uint8Array"]) {
    execFileSync(process.execPath, ["--input-type=module", "--eval", script, view]);
  }
});

test("rendition hashes binary subarrays across SHA block boundaries without mutation", () => {
  for (const size of [0, 1, 55, 56, 63, 64, 65, 1024, 65537]) {
    const backing = new Uint8Array(size + 14);
    for (let i = 0; i < backing.length; i++) backing[i] = (i * 37 + 129) & 255;
    const view = backing.subarray(7, 7 + size);
    const before = backing.slice();
    assert.equal(api.renditionId(view), createHash("sha256").update(view).digest("hex"));
    assert.deepEqual(backing, before);
  }
});

test("identity v1 uses exact UTF-8 and published vectors", () => {
  assert.equal(api.podcastKey("guid", "550e8400-e29b-41d4-a716-446655440000"), podcast);
  assert.equal(api.episodeKey(podcast, "ep-1"), episode);
  assert.equal(api.renditionId(new TextEncoder().encode("abc")),
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
  assert.equal(api.renditionId(new Uint8Array()),
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
  assert.equal(api.renditionId(new Uint8Array([73, 68, 51, 4, 0, 0, 0, 0, 0, 0, 97, 98, 99])),
    "55b7caddf6bed81d6a7ecd14de25824d133f2fcb12ea24e635423af35daafb27");
  fails("INVALID_ARGUMENT", () => api.renditionId(new Int16Array()));
  assert.equal(api.podcastKey("feed", "https://example.org/podcast.xml"),
    "866cfc7c8607c56170805fc4fb81147e7842d34cbb9054f1cfd4958818e6b49a");
  assert.notEqual(api.podcastKey("guid", "é"), api.podcastKey("guid", "e\u0301"));
  assert.notEqual(api.episodeKey(podcast, "ep-1"), api.episodeKey(podcast, " ep-1"));
  assert.equal(api.podcastKey("guid", "😀".repeat(1024)).length, 64);
  for (const input of ["", "private\0guid", "😀".repeat(1025)]) {
    fails("INVALID_IDENTITY", () => api.podcastKey("guid", input));
  }
  fails("INVALID_IDENTITY", () => api.podcastKey("other", "id"));
  fails("INVALID_IDENTITY", () => api.episodeKey(podcast.toUpperCase(), "ep-1"));
  for (const value of ["\ud800", "\udc00", "a\ud800b"]) {
    fails("INVALID_ARGUMENT", () => api.podcastKey("guid", value));
  }
});

test("PCM v1 marks and resolves shifted and resized local intervals", () => {
  assert.equal(pcmMark.version, 1);
  assert.equal(pcmMark.segments[0].algorithm, "pcm8k-sha256-v0");
  assert.deepEqual(api.validateManifest(pcmJson), pcmMark);
  const local = concat(Int16Array, pcm(500, 99), referencePcm.subarray(0, 16000),
    pcm(1500, 88), referencePcm.subarray(24000));
  const before = local.slice();
  const result = api.resolvePcm(local, episode, pcmJson);
  assert.deepEqual(result, {
    version: 1, episodeKey: episode,
    clock: "pcm-8000hz", evidence: "exact-boundary-anchors",
    segments: [{ category: "sponsor", startMs: 2500, endMs: 4000 }],
  });
  assert.deepEqual(local, before);
  const absent = concat(Int16Array, referencePcm.subarray(0, 16000), referencePcm.subarray(24000));
  assert.deepEqual(api.resolvePcm(absent, episode, pcmJson).segments, []);
});

test("PCM refuses missing, globally ambiguous, reversed and overlapping anchors", () => {
  fails("MISSING_ANCHOR", () => api.resolvePcm(new Int16Array(40000), episode, pcmJson));
  const repeated = concat(Int16Array, referencePcm, referencePcm);
  fails("AMBIGUOUS_ANCHOR", () => api.resolvePcm(repeated, episode, pcmJson));
  fails("AMBIGUOUS_ANCHOR", () => api.markPcm(new Int16Array(40000), episode, 2000, 3000));
  fails("AMBIGUOUS_ANCHOR", () => api.markPcm(repeated, episode, 2000, 3000));
  fails("EPISODE_MISMATCH", () => api.resolvePcm(referencePcm, other, pcmJson));
  const reversed = structuredClone(pcmMark);
  [reversed.segments[0].before, reversed.segments[0].after] =
    [reversed.segments[0].after, reversed.segments[0].before];
  fails("ANCHOR_ORDER", () => api.resolvePcm(referencePcm, episode, JSON.stringify(reversed)));
  const overlap = { ...pcmMark, segments: [pcmMark.segments[0], pcmMark.segments[0]] };
  fails("OVERLAPPING_SEGMENTS", () => api.resolvePcm(referencePcm, episode, JSON.stringify(overlap)));
});

test("MP3 v1 marks frames and exact frame milliseconds, resolves shifted and absent gaps", () => {
  assert.equal(mp3Mark.segments[0].algorithm, "mp3-frames-sha256-v1");
  assert.equal(mp3Mark.segments[0].startMs, frameMs(16));
  assert.equal(mp3Mark.segments[0].endMs, frameMs(24));
  assert.deepEqual(api.markMp3(referenceMp3, episode, frameMs(16), frameMs(24)), mp3Mark);
  const local = concat(Uint8Array, mp3Frames(5, 80), referenceMp3.subarray(0, 16 * 417),
    mp3Frames(12, 150), referenceMp3.subarray(24 * 417));
  const original = local.slice();
  assert.deepEqual(api.resolveMp3(local, episode, mp3Json), {
    version: 1, episodeKey: episode,
    clock: "mpeg1-layer3-frames", evidence: "exact-boundary-anchors",
    segments: [{ category: "sponsor", startMs: frameMs(21), endMs: frameMs(33) }],
  });
  assert.deepEqual(local, original);
  const absent = concat(Uint8Array, referenceMp3.subarray(0, 16 * 417),
    referenceMp3.subarray(24 * 417));
  assert.deepEqual(api.resolveMp3(absent, episode, mp3Json).segments, []);
  const withMetadata = concat(Uint8Array, new Uint8Array([73, 68, 51, 4, 0, 0, 0, 0, 0, 0]),
    referenceMp3);
  assert.deepEqual(api.markMp3Frames(withMetadata, episode, 16, 24), mp3Mark);
});

test("MP3 errors preserve exact fail-closed behavior", () => {
  fails("MISSING_ANCHOR", () => api.resolveMp3(mp3Frames(48, 100), episode, mp3Json));
  const repeated = concat(Uint8Array, referenceMp3, referenceMp3);
  fails("AMBIGUOUS_ANCHOR", () => api.resolveMp3(repeated, episode, mp3Json));
  fails("AMBIGUOUS_ANCHOR", () => api.markMp3Frames(repeated, episode, 16, 24));
  fails("EPISODE_MISMATCH", () => api.resolveMp3(referenceMp3, other, mp3Json));
  for (const invalid of [new Uint8Array(), referenceMp3.subarray(0, 416),
    new Uint8Array([1, 2, 3, 4])]) {
    fails("INVALID_AUDIO", () => api.markMp3Frames(invalid, episode, 16, 24));
  }
  fails("INVALID_AUDIO", () => api.markMp3Frames(referenceMp3, episode, 7, 24));
  fails("INVALID_AUDIO", () => api.markMp3Frames(referenceMp3, episode, 16, 45));
  fails("INVALID_AUDIO", () => api.markMp3(referenceMp3, episode, frameMs(16) + 1, frameMs(24)));
  const seekHeader = referenceMp3.slice();
  seekHeader.set(new TextEncoder().encode("Xing"), 36);
  fails("INVALID_AUDIO", () => api.markMp3Frames(seekHeader, episode, 16, 24));
});

test("original JSON is strictly validated and algorithms cannot cross resolvers", () => {
  for (const json of [
    "{", "[]", "null",
    '{"version":1,"version":1,"episodeKey":"' + episode + '","segments":[]}',
    JSON.stringify({ ...pcmMark, extra: true }),
    JSON.stringify({ ...pcmMark, version: 0 }),
    JSON.stringify({ ...pcmMark, segments: [{ ...pcmMark.segments[0], extra: true }] }),
    JSON.stringify({ ...pcmMark, segments: [{ ...pcmMark.segments[0], before: "bad" }] }),
    JSON.stringify({ ...pcmMark, segments: [{ ...pcmMark.segments[0], startMs: 1000.5 }] }),
    " ".repeat(1048577),
  ]) {
    fails("INVALID_MANIFEST", () => api.validateManifest(json));
  }
  fails("INVALID_MANIFEST", () => api.resolveMp3(referenceMp3, episode, pcmJson));
  fails("INVALID_MANIFEST", () => api.resolvePcm(referencePcm, episode, mp3Json));
  assert.deepEqual(api.resolvePcm(new Int16Array(), episode,
    JSON.stringify({ version: 1, episodeKey: episode, segments: [] })).segments, []);
});

test("JS and Wasm boundaries reject type mistakes and numeric truncation", () => {
  fails("INVALID_ARGUMENT", () => createSoundskip("https://example.org/code.wasm"));
  fails("INVALID_ARGUMENT", () => api.podcastKey(123, "id"));
  fails("INVALID_ARGUMENT", () => api.markPcm(new Uint8Array(5), episode, 2000, 3000));
  fails("INVALID_ARGUMENT", () => api.markMp3Frames([], episode, 16, 24));
  fails("INVALID_ARGUMENT", () => api.validateManifest(pcmMark));
  fails("INVALID_ARGUMENT", () => api.markPcm(referencePcm, episode, "2000", 3000));
  for (const bad of [NaN, Infinity, -Infinity, -1, 1.5, 2 ** 32, Number.MAX_SAFE_INTEGER]) {
    fails("INVALID_ARGUMENT", () => api.markPcm(referencePcm, episode, bad, 3000));
    fails("INVALID_ARGUMENT", () => api.markMp3Frames(referenceMp3, episode, 16, bad));
    assert.throws(() => raw.markPcm(referencePcm, episode, bad, 3000),
      (error) => JSON.parse(error).code === "INVALID_ARGUMENT");
  }
  fails("INVALID_MANIFEST", () => api.markPcm(referencePcm, episode, 1011, 3000));
  fails("INVALID_AUDIO", () => api.markPcm(new Int16Array(5), episode, 2000, 3000));
});
