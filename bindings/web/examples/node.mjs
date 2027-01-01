import { readFileSync } from "node:fs";
import { createSoundskip } from "../pkg/browser/index.js";
import { pcm } from "./synthetic.mjs";

const code = readFileSync(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url));
const api = createSoundskip(code);
const key = api.episodeKey(api.podcastKey("guid", "synthetic-podcast"), "synthetic-episode");
const audio = pcm(5000);
const manifest = api.markPcm(audio, key, 2000, 3000);
const matcher = api.createPcmMatcher(key, JSON.stringify(manifest), audio.byteLength);
try {
  for (let at = 0; at < audio.length; at += 997) {
    matcher.push(audio.subarray(at, at + 997));
  }
  console.log(JSON.stringify(matcher.finish("complete"), null, 2));
} finally {
  matcher.cancel();
}
