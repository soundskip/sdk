import { readFileSync } from "node:fs";
import { createSoundskip } from "../pkg/browser/index.js";
import { pcm } from "./synthetic.mjs";

const code = readFileSync(new URL("../pkg/browser/wasm/soundskip_web_bg.wasm", import.meta.url));
const api = createSoundskip(code);
const key = api.episodeKey(api.podcastKey("guid", "synthetic-podcast"), "synthetic-episode");
const audio = pcm(5000);
const manifest = api.markPcm(audio, key, 2000, 3000);
console.log(JSON.stringify(api.resolvePcm(audio, key, JSON.stringify(manifest)), null, 2));
