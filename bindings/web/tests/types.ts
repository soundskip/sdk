import { createSoundskip, SoundskipError, type Manifest, type Resolution } from "../pkg/browser/index.js";

const api = createSoundskip(new Uint8Array());
const key: string = api.episodeKey(api.podcastKey("guid", "podcast"), "episode");
const rendition: string = api.renditionId(new Uint8Array());
void rendition;
const mark: Manifest = api.markPcm(new Int16Array(), key, 1000, 2000);
const pcm: Resolution<"pcm-8000hz"> = api.resolvePcm(new Int16Array(), key, JSON.stringify(mark));
const mp3: Resolution<"mpeg1-layer3-frames"> =
  api.resolveMp3(new Uint8Array(), key, JSON.stringify(api.markMp3Frames(new Uint8Array(), key, 8, 16)));
const clock: "mpeg1-layer3-frames" = mp3.clock;
const evidence: "exact-boundary-anchors" = pcm.evidence;
const code: string = new SoundskipError("INVALID_AUDIO", "invalid").code;
api.validateManifest("{}");
api.markMp3(new Uint8Array(), key, 200, 400);
void [clock, evidence, code];
// @ts-expect-error PCM has a different clock.
const wrongClock: Resolution<"pcm-8000hz"> = mp3;
// @ts-expect-error PCM samples cannot be compressed bytes.
api.markPcm(new Uint8Array(), key, 1000, 2000);
// @ts-expect-error Manifest input must retain original JSON text.
api.resolvePcm(new Int16Array(), key, mark);
// @ts-expect-error Only exact supported identity kinds are accepted.
api.podcastKey("provider", "id");
// @ts-expect-error Initialization must never implicitly fetch code.
createSoundskip("https://example.org/code.wasm");
void wrongClock;
