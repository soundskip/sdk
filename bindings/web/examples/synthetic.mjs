export function pcm(milliseconds, seed = 123456789) {
  const samples = new Int16Array(milliseconds * 8);
  for (let i = 0; i < samples.length; i++) {
    seed ^= seed << 13;
    seed ^= seed >>> 17;
    seed ^= seed << 5;
    samples[i] = seed;
  }
  return samples;
}

export function mp3Frames(count, first = 0) {
  const bytes = new Uint8Array(count * 417);
  for (let frame = 0; frame < count; frame++) {
    const offset = frame * 417;
    let state = first + frame + 1;
    for (let i = 4; i < 417; i++) {
      state = (Math.imul(state, 1664525) + 1013904223) | 0;
      bytes[offset + i] = state >>> 24;
    }
    bytes.set([0xff, 0xfb, 0x90, 0], offset);
  }
  return bytes;
}

export function concat(Type, ...parts) {
  const result = new Type(parts.reduce((sum, part) => sum + part.length, 0));
  let offset = 0;
  for (const part of parts) {
    result.set(part, offset);
    offset += part.length;
  }
  return result;
}
