import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createSoundskip, SoundskipError } from "../pkg/browser/index.js";
import * as raw from "../pkg/browser/wasm/soundskip_web.js";
import { pcm, mp3Frames, concat } from "../examples/synthetic.mjs";

globalThis.fetch = () => { throw new Error("network forbidden"); };
const api = createSoundskip(readFileSync(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url)));
const episode = "0".repeat(64);
const samples = pcm(5000);
const pcmJson = JSON.stringify(api.markPcm(samples, episode, 2000, 3000));
const bytes = mp3Frames(48);
const mp3Json = JSON.stringify(api.markMp3Frames(bytes, episode, 16, 24));

function fails(code, fn) {
  assert.throws(fn, (error) => error instanceof SoundskipError && error.code === code);
}

for (const [name, input, manifest, Type, clock, sizes] of [
  ["Pcm", samples, pcmJson, Int16Array, "pcm-8000hz", [1, 79, 80, 257, 8192, samples.length]],
  ["Mp3", bytes, mp3Json, Uint8Array, "mpeg1-layer3-frames", [1, 2, 3, 4, 417, 997, 4096, bytes.length]],
]) {
  test(`${name} arbitrary chunks equal batch results without early candidates`, () => {
    const expected = api[`resolve${name}`](input, episode, manifest);
    const original = input.slice();
    for (const size of sizes) {
      const matcher = api[`create${name}Matcher`](episode, manifest, input.byteLength);
      let progress = matcher.push(new Type());
      for (let at = 0; at < input.length; at += size) {
        progress = matcher.push(input.subarray(at, at + size));
        assert.deepEqual(Object.keys(progress).sort(),
          ["clock", "inputBytes", "audioUnits", "windowsHashed", "bufferedAudioBytes"].sort());
        assert.equal(progress.clock, clock);
        assert.ok(progress.bufferedAudioBytes <= (name === "Pcm" ? 16000 : 9 * 1441 + 128));
      }
      assert.equal(progress.inputBytes, input.byteLength);
      assert.equal(progress.audioUnits, name === "Pcm" ? input.length : 48);
      assert.ok(progress.windowsHashed > 0);
      assert.deepEqual(matcher.finish("complete"), expected);
      fails("INVALID_STATE", () => matcher.push(new Type()));
      fails("INVALID_STATE", () => matcher.finish("complete"));
      matcher.cancel();
    }
    assert.deepEqual(input, original);
  });

  test(`${name} completion, cancellation and length checks fail closed`, () => {
    let matcher = api[`create${name}Matcher`](episode, manifest);
    matcher.push(input);
    fails("INVALID_AUDIO", () => matcher.finish("incomplete"));
    fails("INVALID_STATE", () => matcher.finish("complete"));
    matcher = api[`create${name}Matcher`](episode, manifest);
    matcher.push(input);
    fails("INVALID_ARGUMENT", () => matcher.finish());
    fails("INVALID_STATE", () => matcher.finish("complete"));
    matcher = api[`create${name}Matcher`](episode, manifest);
    matcher.cancel();
    matcher.cancel();
    fails("INVALID_STATE", () => matcher.push(input));
    fails("INVALID_STATE", () => matcher.finish("complete"));
    matcher = api[`create${name}Matcher`](episode, manifest, input.byteLength + 2);
    matcher.push(input);
    fails("INVALID_AUDIO", () => matcher.finish("complete"));
    matcher = api[`create${name}Matcher`](episode, manifest, input.byteLength);
    matcher.push(input.subarray(0, input.length - (name === "Pcm" ? 80 : 417)));
    fails("INVALID_AUDIO", () => matcher.finish("complete"));
    matcher = api[`create${name}Matcher`](episode, manifest, input.byteLength - 2);
    fails("INVALID_AUDIO", () => matcher.push(input));
    fails("INVALID_STATE", () => matcher.finish("complete"));
    for (const length of [-1, NaN, Infinity, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
      fails("INVALID_ARGUMENT", () => api[`create${name}Matcher`](episode, manifest, length));
    }
    fails("EPISODE_MISMATCH", () => api[`create${name}Matcher`]("f".repeat(64), manifest));
    const version0 = JSON.parse(manifest);
    version0.version = 0;
    fails("INVALID_MANIFEST", () => api[`create${name}Matcher`](episode, JSON.stringify(version0)));
  });

  test(`${name} rejects later repetitions across pushes and missing anchors`, () => {
    const matcher = api[`create${name}Matcher`](episode, manifest);
    matcher.push(input);
    matcher.push(input);
    fails("AMBIGUOUS_ANCHOR", () => matcher.finish("complete"));
    const missing = api[`create${name}Matcher`](episode, manifest);
    missing.push(name === "Pcm" ? pcm(5000, 99) : mp3Frames(48, 99));
    fails("MISSING_ANCHOR", () => missing.finish("complete"));
  });
}

test("streamed shifted, resized and removed gaps match batch candidates", () => {
  for (const [name, Type, input, manifest, start, end, prefix, replacement] of [
    ["Pcm", Int16Array, samples, pcmJson, 16000, 24000, pcm(500, 99), pcm(1500, 88)],
    ["Mp3", Uint8Array, bytes, mp3Json, 16 * 417, 24 * 417, mp3Frames(5, 80), mp3Frames(12, 150)],
  ]) {
    for (const listener of [
      concat(Type, prefix, input.subarray(0, start), replacement, input.subarray(end)),
      concat(Type, input.subarray(0, start), input.subarray(end)),
    ]) {
      const matcher = api[`create${name}Matcher`](episode, manifest, listener.byteLength);
      for (let at = 0; at < listener.length; at += 631) matcher.push(listener.subarray(at, at + 631));
      assert.deepEqual(matcher.finish("complete"), api[`resolve${name}`](listener, episode, manifest));
    }
  }
});

test("MP3 metadata, frame and trailer splits preserve exact clocks", () => {
  const header = new Uint8Array([73, 68, 51, 4, 0, 16, 0, 0, 0, 3]);
  const footer = new Uint8Array([51, 68, 73, 4, 0, 16, 0, 0, 0, 3]);
  const trailer = new Uint8Array(128);
  trailer.set([84, 65, 71]);
  const tagged = concat(Uint8Array, header, new Uint8Array(3), footer, bytes, trailer);
  const matcher = api.createMp3Matcher(episode, mp3Json, tagged.byteLength);
  for (const byte of tagged) matcher.push(new Uint8Array([byte]));
  assert.deepEqual(matcher.finish("complete"), api.resolveMp3(tagged, episode, mp3Json));
  for (const truncated of [tagged.subarray(0, 9), bytes.subarray(0, -1), tagged.subarray(0, -1)]) {
    const partial = api.createMp3Matcher(episode, mp3Json);
    partial.push(truncated);
    fails("INVALID_AUDIO", () => partial.finish("complete"));
  }
  const invalid = api.createMp3Matcher(episode, mp3Json);
  fails("INVALID_AUDIO", () => invalid.push(new Uint8Array([0, 0, 0, 0])));
  fails("INVALID_STATE", () => invalid.finish("complete"));
});

test("PCM expects whole decoded sample bytes and cannot accept compressed arrays", () => {
  fails("INVALID_AUDIO", () => api.createPcmMatcher(episode, pcmJson, 3));
  const matcher = api.createPcmMatcher(episode, pcmJson);
  fails("INVALID_ARGUMENT", () => matcher.push(new Uint8Array()));
  fails("INVALID_STATE", () => matcher.finish("complete"));
});

test("raw Wasm handles validate numeric lengths and consume finish state", () => {
  for (const [Native, manifest, input] of [[raw.PcmMatcher, pcmJson, samples], [raw.Mp3Matcher, mp3Json, bytes]]) {
    assert.throws(() => new Native(episode, manifest, NaN), /INVALID_ARGUMENT/);
    const matcher = new Native(episode, manifest);
    matcher.push(input);
    assert.throws(() => matcher.finish("not-complete"), /INVALID_ARGUMENT/);
    assert.throws(() => matcher.finish("complete"), /INVALID_STATE/);
    matcher.free();
  }
});
