/** Made-up audio and bindings for the API tests. */
const enc = new TextEncoder();
/** `count` copies of one MP3 frame of `length` bytes that starts with `header`. */
export function frames(count: number, header: number[], length: number) {
  const frame = new Uint8Array(length);
  frame.set(header);
  const out = new Uint8Array(count * length);
  for (let i = 0; i < count; i++) out.set(frame, i * length);
  return out;
}
/** The apps' MP3: 128 kbps at 48 kHz, 384-byte frames of 24 ms, so a minute is 960,000 bytes. */
export const loud = (count: number) =>
  frames(count, [0xff, 0xfb, 0x94, 0xc4], 384);
/** MPEG-2 at 8 kbps and 24 kHz: 24-byte frames of 24 ms, a minute in 60,000 bytes. */
export const quiet = (count: number) =>
  frames(count, [0xff, 0xf3, 0x14, 0xc4], 24);
export const join = (...parts: Uint8Array[]) => {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  parts.reduce((at, p) => (out.set(p, at), at + p.length), 0);
  return out;
};
/** `seconds` of 16 kHz mono 16-bit WAV, PCM unless `format` says otherwise. */
export function wavFile(seconds: number, format = 1, subformat = 1) {
  const rate = 16_000;
  const extensible = format === 0xfffe;
  const fmt = extensible ? 40 : 16;
  const wav = new Uint8Array(20 + fmt + 8 + rate * 2 * seconds);
  const view = new DataView(wav.buffer);
  wav.set(enc.encode("RIFF"), 0);
  view.setUint32(4, wav.length - 8, true);
  wav.set(enc.encode("WAVEfmt "), 8);
  view.setUint32(16, fmt, true);
  view.setUint16(20, format, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  if (extensible) {
    view.setUint16(36, 22, true);
    view.setUint16(44, subformat, true);
  }
  wav.set(enc.encode("data"), 20 + fmt);
  view.setUint32(24 + fmt, rate * 2 * seconds, true);
  return wav;
}

/** Just under a second of the apps' MP3. */

/** The rate limit binding's fixed window, counted on a clock the test moves. */
export function limiterOn(
  clock: { now: number },
  limit = 120,
  period = 60_000,
): RateLimit {
  let window = Math.floor(clock.now / period);
  let count = 0;
  return {
    limit: async () => {
      const current = Math.floor(clock.now / period);
      if (current !== window) {
        window = current;
        count = 0;
      }
      count += 1;
      return { success: count <= limit };
    },
  } as RateLimit;
}
