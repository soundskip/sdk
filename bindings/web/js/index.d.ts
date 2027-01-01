export type ErrorCode =
  | "INVALID_ARGUMENT"
  | "INVALID_IDENTITY"
  | "INVALID_MANIFEST"
  | "INVALID_AUDIO"
  | "INVALID_ACOUSTIC_DATA"
  | "INVALID_STATE"
  | "EPISODE_MISMATCH"
  | "MISSING_ANCHOR"
  | "AMBIGUOUS_ANCHOR"
  | "ANCHOR_ORDER"
  | "OVERLAPPING_SEGMENTS"
  | "INTERNAL";

export declare class SoundskipError extends Error {
  readonly code: ErrorCode;
  constructor(code: ErrorCode, message: string);
}

export type Algorithm = "pcm8k-sha256-v0" | "mp3-frames-sha256-v1";

export interface Segment {
  category: "sponsor";
  startMs: number;
  endMs: number;
  algorithm: Algorithm;
  before: string;
  after: string;
}

export interface Manifest {
  version: 1;
  episodeKey: string;
  segments: Segment[];
}

export interface LocalSegment {
  category: "sponsor";
  startMs: number;
  endMs: number;
}

export type Clock = "pcm-8000hz" | "mpeg1-layer3-frames";

export interface Resolution<C extends Clock = Clock> {
  version: 1;
  episodeKey: string;
  segments: LocalSegment[];
  clock: C;
  evidence: "exact-boundary-anchors";
}

export interface StreamProgress<C extends Clock = Clock> {
  clock: C;
  inputBytes: number;
  /** Decoded samples for PCM; encoded frames for MP3. */
  audioUnits: number;
  windowsHashed: number;
  /** Retained audio payload, excluding input copies and manifest state. */
  bufferedAudioBytes: number;
}

export interface ExactMatcher<Input, C extends Clock> {
  /** Arbitrary chunk boundaries; no provisional intervals or candidates. */
  push(input: Input): StreamProgress<C>;
  /** Only complete, verified EOF can produce a result. Always closes the matcher. */
  finish(end: "complete" | "incomplete"): Resolution<C>;
  /** Idempotently release Wasm state without a result. */
  cancel(): void;
}

/** Opaque local document; serialize as JSON for resolveAcousticPcm, never as v1. */
export interface AcousticDocument {
  readonly algorithm: "soundskip-local-spectral-v1";
  readonly [field: string]: unknown;
}

export interface AcousticPolicy {
  /** Default 0.94; allowed range 0.8 through 1.0. Not a probability. */
  minSimilarity?: number;
  /** Default 0.06; allowed range 0.01 through 0.2. */
  minMargin?: number;
  /** Default true; false permits unknown-gap boundary-only proposals. */
  requireKnownInside?: boolean;
}

export interface MatchEvidence {
  bestSimilarity: number;
  runnerUpSimilarity: number;
  unique: boolean;
  /** 64-sample hop index, or null when not unique. */
  frame: number | null;
}

export interface AcousticResolution {
  algorithm: "soundskip-local-spectral-v1";
  clock: "decoded-mono-pcm-8000hz";
  evidence: "local-spectral-anchors";
  before: MatchEvidence;
  after: MatchEvidence;
  inside: MatchEvidence | null;
  gap: "known-marked-audio" | "unknown" | "removed";
  withheld: "missing-or-ambiguous-boundary" | "boundary-order" | "unknown-gap" | null;
  totalSamples: number;
  interval: {
    startSample: number;
    endSample: number;
    /** Nominal quantization only, not an acoustic alignment error bound. */
    uncertaintySamples: number;
  } | null;
}

export interface Soundskip {
  podcastKey(kind: "guid" | "feed", identifier: string): string;
  episodeKey(podcastKey: string, guid: string): string;
  /** Exact-byte SHA-256, including metadata; optional local identity. */
  renditionId(bytes: Uint8Array): string;
  /** Accept the original JSON text to preserve duplicate-field rejection. */
  validateManifest(manifestJson: string): Manifest;
  /** Samples must already be signed i16, mono, 8000 Hz. Times use a 10 ms grid. */
  markPcm(samples: Int16Array, episodeKey: string, startMs: number, endMs: number): Manifest;
  resolvePcm(samples: Int16Array, episodeKey: string, manifestJson: string): Resolution<"pcm-8000hz">;
  /** Times must name exact encoded MPEG-1 Layer III frame boundaries. */
  markMp3(bytes: Uint8Array, episodeKey: string, startMs: number, endMs: number): Manifest;
  /** Half-open frame interval; requires eight adjacent raw frames on each side. */
  markMp3Frames(bytes: Uint8Array, episodeKey: string, startFrame: number, endFrame: number): Manifest;
  resolveMp3(bytes: Uint8Array, episodeKey: string, manifestJson: string): Resolution<"mpeg1-layer3-frames">;
  /** Expected byte count is decoded PCM bytes (samples * 2), not download bytes. */
  createPcmMatcher(episodeKey: string, manifestJson: string, expectedInputBytes?: number): ExactMatcher<Int16Array, "pcm-8000hz">;
  /** Expected byte count includes raw MP3 metadata. No MP3 decoding occurs. */
  createMp3Matcher(episodeKey: string, manifestJson: string, expectedInputBytes?: number): ExactMatcher<Uint8Array, "mpeg1-layer3-frames">;
  /** Normalized signed i16 mono 8000 Hz; boundaries use samples, not milliseconds. */
  markAcousticPcm(samples: Int16Array, startSample: number, endSample: number, includeInside?: boolean): AcousticDocument;
  /** Explicit opt-in, separate from exact v1 matching; never an automatic fallback. */
  resolveAcousticPcm(samples: Int16Array, documentJson: string, policy?: AcousticPolicy): AcousticResolution;
}

/** Shared synchronous Wasm instance; initialization performs no fetch or file access. */
export declare function createSoundskip(module: BufferSource | (WebAssembly.Module & object)): Soundskip;
