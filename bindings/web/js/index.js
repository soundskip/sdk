import * as wasm from "./wasm/soundskip_web.js";

export class SoundskipError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "SoundskipError";
    this.code = code;
  }
}

function text(value, name) {
  if (typeof value !== "string") {
    throw new SoundskipError("INVALID_ARGUMENT", `${name} must be a string`);
  }
  // UTF-8 encoders replace lone surrogates, which would change exact identities.
  for (let i = 0; i < value.length; i++) {
    const unit = value.charCodeAt(i);
    if (unit >= 0xd800 && unit <= 0xdbff) {
      const next = value.charCodeAt(++i);
      if (!(next >= 0xdc00 && next <= 0xdfff)) {
        throw new SoundskipError("INVALID_ARGUMENT", `${name} must be well-formed Unicode`);
      }
    } else if (unit >= 0xdc00 && unit <= 0xdfff) {
      throw new SoundskipError("INVALID_ARGUMENT", `${name} must be well-formed Unicode`);
    }
  }
  return value;
}

function number(value, name) {
  if (typeof value !== "number") {
    throw new SoundskipError("INVALID_ARGUMENT", `${name} must be a number`);
  }
  return value;
}

function boolean(value, name) {
  if (typeof value !== "boolean") {
    throw new SoundskipError("INVALID_ARGUMENT", `${name} must be a boolean`);
  }
  return value;
}

function policyOptions(policy = {}) {
  if (policy === null || typeof policy !== "object" || Array.isArray(policy) ||
      Object.keys(policy).some((key) => !["minSimilarity", "minMargin", "requireKnownInside"].includes(key))) {
    throw new SoundskipError("INVALID_ARGUMENT", "expected acoustic policy options");
  }
  return [
    policy.minSimilarity === undefined ? undefined : number(policy.minSimilarity, "minSimilarity"),
    policy.minMargin === undefined ? undefined : number(policy.minMargin, "minMargin"),
    policy.requireKnownInside === undefined ? undefined : boolean(policy.requireKnownInside, "requireKnownInside"),
  ];
}

function array(value, type, name) {
  if (!(value instanceof type)) {
    throw new SoundskipError("INVALID_ARGUMENT", `${name} must be a ${type.name}`);
  }
  return value;
}

function call(fn, ...args) {
  try {
    return fn(...args);
  } catch (error) {
    if (typeof error === "string") {
      const detail = JSON.parse(error);
      throw new SoundskipError(detail.code, detail.message);
    }
    throw error;
  }
}

function decoded(fn, ...args) {
  return JSON.parse(call(fn, ...args));
}

function resolved(clock, fn, ...args) {
  return {
    ...decoded(fn, ...args),
    clock,
    evidence: "exact-boundary-anchors",
  };
}

function matcher(Native, Type, clock, episodeKey, manifestJson, expectedInputBytes) {
  let native = call(() => new Native(text(episodeKey, "episodeKey"), text(manifestJson, "manifestJson"),
    expectedInputBytes === undefined ? undefined : number(expectedInputBytes, "expectedInputBytes")));
  function open() {
    if (native === null) throw new SoundskipError("INVALID_STATE", "matcher is closed");
  }
  function cancel() {
    if (native !== null) {
      native.free();
      native = null;
    }
  }
  return Object.freeze({
    push(input) {
      open();
      try {
        return decoded(() => native.push(array(input, Type, "input")));
      } catch (error) {
        cancel();
        throw error;
      }
    },
    finish(end) {
      open();
      try {
        if (end !== "complete" && end !== "incomplete") {
          throw new SoundskipError("INVALID_ARGUMENT", "expected complete or incomplete");
        }
        return resolved(clock, () => native.finish(end));
      } finally {
        cancel();
      }
    },
    cancel,
  });
}

/** Initialization is synchronous and only accepts already-loaded Wasm code. */
export function createSoundskip(module) {
  if (!(module instanceof WebAssembly.Module) &&
      !(module instanceof ArrayBuffer) && !ArrayBuffer.isView(module)) {
    throw new SoundskipError("INVALID_ARGUMENT", "expected Wasm bytes or a WebAssembly.Module");
  }
  const input = ArrayBuffer.isView(module)
    ? new Uint8Array(module.buffer, module.byteOffset, module.byteLength)
    : module;
  wasm.initSync({ module: input });
  return Object.freeze({
    podcastKey: (kind, identifier) =>
      call(wasm.podcastKey, text(kind, "kind"), text(identifier, "identifier")),
    episodeKey: (podcastKey, guid) =>
      call(wasm.episodeKey, text(podcastKey, "podcastKey"), text(guid, "guid")),
    renditionId: (bytes) => call(wasm.renditionId, array(bytes, Uint8Array, "bytes")),
    validateManifest: (manifestJson) =>
      decoded(wasm.validateManifest, text(manifestJson, "manifestJson")),
    markPcm: (samples, episodeKey, startMs, endMs) =>
      decoded(wasm.markPcm, array(samples, Int16Array, "samples"),
        text(episodeKey, "episodeKey"), number(startMs, "startMs"), number(endMs, "endMs")),
    resolvePcm: (samples, episodeKey, manifestJson) =>
      resolved("pcm-8000hz", wasm.resolvePcm, array(samples, Int16Array, "samples"),
        text(episodeKey, "episodeKey"), text(manifestJson, "manifestJson")),
    markMp3: (bytes, episodeKey, startMs, endMs) =>
      decoded(wasm.markMp3, array(bytes, Uint8Array, "bytes"),
        text(episodeKey, "episodeKey"), number(startMs, "startMs"), number(endMs, "endMs")),
    markMp3Frames: (bytes, episodeKey, startFrame, endFrame) =>
      decoded(wasm.markMp3Frames, array(bytes, Uint8Array, "bytes"),
        text(episodeKey, "episodeKey"), number(startFrame, "startFrame"),
        number(endFrame, "endFrame")),
    resolveMp3: (bytes, episodeKey, manifestJson) =>
      resolved("mpeg1-layer3-frames", wasm.resolveMp3, array(bytes, Uint8Array, "bytes"),
        text(episodeKey, "episodeKey"), text(manifestJson, "manifestJson")),
    createPcmMatcher: (episodeKey, manifestJson, expectedInputBytes) =>
      matcher(wasm.PcmMatcher, Int16Array, "pcm-8000hz", episodeKey, manifestJson, expectedInputBytes),
    createMp3Matcher: (episodeKey, manifestJson, expectedInputBytes) =>
      matcher(wasm.Mp3Matcher, Uint8Array, "mpeg1-layer3-frames", episodeKey, manifestJson, expectedInputBytes),
    markAcousticPcm: (samples, startSample, endSample, includeInside = true) =>
      decoded(wasm.markAcousticPcm, array(samples, Int16Array, "samples"),
        number(startSample, "startSample"), number(endSample, "endSample"),
        boolean(includeInside, "includeInside")),
    resolveAcousticPcm: (samples, documentJson, policy) =>
      decoded(wasm.resolveAcousticPcm, array(samples, Int16Array, "samples"),
        text(documentJson, "documentJson"), ...policyOptions(policy)),
  });
}
