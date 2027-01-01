export type ErrorCode =
  | "INVALID_ARGUMENT"
  | "INVALID_IDENTITY"
  | "INVALID_MANIFEST"
  | "INVALID_AUDIO"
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
}

/** Shared synchronous Wasm instance; initialization performs no fetch or file access. */
export declare function createSoundskip(module: BufferSource | (WebAssembly.Module & object)): Soundskip;
