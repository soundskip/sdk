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

const pcmStream = api.createPcmMatcher(key, JSON.stringify(mark), 80000);
const progressClock: "pcm-8000hz" = pcmStream.push(new Int16Array()).clock;
const streamResult: Resolution<"pcm-8000hz"> = pcmStream.finish("complete");
const mp3Stream = api.createMp3Matcher(key, JSON.stringify(mark));
mp3Stream.push(new Uint8Array());
mp3Stream.cancel();
// @ts-expect-error Completion must be explicit.
pcmStream.finish();
// @ts-expect-error Only verified completion or explicit incompleteness is accepted.
pcmStream.finish(true);
// @ts-expect-error PCM streams accept samples, not compressed bytes.
pcmStream.push(new Uint8Array());
// @ts-expect-error Progress cannot expose candidate intervals.
pcmStream.push(new Int16Array()).segments;
const document = api.markAcousticPcm(new Int16Array(), 32019, 64043);
const acoustic = api.resolveAcousticPcm(new Int16Array(), JSON.stringify(document));
const acousticClock: "decoded-mono-pcm-8000hz" = acoustic.clock;
const acousticEvidence: "local-spectral-anchors" = acoustic.evidence;
const sample: number | undefined = acoustic.interval?.startSample;
api.resolveAcousticPcm(new Int16Array(), JSON.stringify(document), { requireKnownInside: false, minSimilarity: 0.94 });
// @ts-expect-error Local acoustic documents are not wire manifests.
const notManifest: Manifest = document;
// @ts-expect-error Acoustic results are separate from exact v1 resolutions.
const notExact: Resolution = acoustic;
// @ts-expect-error The sample clock is not the encoded MP3 clock.
const notMp3Clock: "mpeg1-layer3-frames" = acoustic.clock;
// @ts-expect-error Policy must make boundary-only matching explicit with a boolean.
api.resolveAcousticPcm(new Int16Array(), "{}", { requireKnownInside: "false" });
// @ts-expect-error Original document JSON is required.
api.resolveAcousticPcm(new Int16Array(), document);
void [progressClock, streamResult, acousticClock, acousticEvidence, sample, notManifest, notExact, notMp3Clock];
