// What a recording upload really is and how long it plays, read from its own bytes, never its
// headers or its size. A low-bitrate file can hide hours in a few megabytes, so the hold is sized
// from the audio itself and an MP3 is counted frame by frame as it streams to Soniox.

/** The most of a body read before admission: enough for an ID3 tag with a small cover. */
export const MAX_PREFIX_BYTES = 1 << 20;

/** Kilobits a second of MPEG-1 and MPEG-2/2.5 Layer III, by bitrate index. */
const V1_KBPS = [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320];
const V2_KBPS = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];

interface Frame {
  length: number;
  samples: number;
  sampleRate: number;
  kbps: number;
}

/** A Layer III frame header at `i`, or null. Other layers and free-format bitrates aren't ours. */
function frameAt(b: Uint8Array, i: number): Frame | null {
  if (b[i] !== 0xff || (b[i + 1] & 0xe0) !== 0xe0) return null;
  const version = (b[i + 1] >> 3) & 3; // 0: MPEG 2.5, 1: reserved, 2: MPEG 2, 3: MPEG 1
  const layer = (b[i + 1] >> 1) & 3; // 1: Layer III
  const bitrate = b[i + 2] >> 4;
  const rate = (b[i + 2] >> 2) & 3;
  if (version === 1 || layer !== 1 || bitrate === 0 || bitrate === 15 || rate === 3)
    return null;
  const v1 = version === 3;
  const kbps = (v1 ? V1_KBPS : V2_KBPS)[bitrate];
  const sampleRate = [44100, 48000, 32000][rate] / (v1 ? 1 : version === 2 ? 2 : 4);
  const samples = v1 ? 1152 : 576;
  const length =
    Math.floor(((samples / 8) * kbps * 1000) / sampleRate) + ((b[i + 2] >> 1) & 1);
  return { length, samples, sampleRate, kbps };
}

/**
 * Layer III frames counted as bytes arrive, in any chunking. Bytes between frames are skipped a
 * byte at a time until a header turns up again, as a decoder resyncs, so they add no time.
 */
export class Mp3Frames {
  seconds = 0;
  frames = 0;
  /** The first frame's bitrate, for the length before the rest has arrived. */
  kbps = 0;
  /** Bytes before the first frame that were neither an ID3 tag nor a frame. */
  junkBeforeFirst = 0;
  private carry = new Uint8Array(0);
  private skip = 0;
  private atStart = true;

  feed(chunk: Uint8Array) {
    if (this.skip >= chunk.length) {
      this.skip -= chunk.length;
      return;
    }
    let buf = chunk.subarray(this.skip);
    this.skip = 0;
    if (this.carry.length) {
      const joined = new Uint8Array(this.carry.length + buf.length);
      joined.set(this.carry);
      joined.set(buf, this.carry.length);
      buf = joined;
    }
    let i = 0;
    while (i < buf.length) {
      if (this.atStart) {
        if (buf.length - i < 10) break;
        this.atStart = false;
        if (buf[i] === 0x49 && buf[i + 1] === 0x44 && buf[i + 2] === 0x33) {
          // ID3v2: a syncsafe size after the flags, plus a footer when flagged.
          const size =
            ((buf[i + 6] & 0x7f) << 21) |
            ((buf[i + 7] & 0x7f) << 14) |
            ((buf[i + 8] & 0x7f) << 7) |
            (buf[i + 9] & 0x7f);
          i += 10 + size + (buf[i + 5] & 0x10 ? 10 : 0);
          continue;
        }
      }
      if (buf.length - i < 4) break;
      const frame = frameAt(buf, i);
      if (!frame) {
        if (!this.frames) this.junkBeforeFirst++;
        i++;
        continue;
      }
      if (!this.frames) this.kbps = frame.kbps;
      this.frames++;
      this.seconds += frame.samples / frame.sampleRate;
      i += frame.length;
    }
    if (i >= buf.length) {
      this.skip = i - buf.length;
      this.carry = new Uint8Array(0);
    } else this.carry = buf.slice(i);
  }
}

export type Probed =
  | { format: "wav"; seconds: number }
  /** `seconds` is the length the first frame's bitrate gives the whole size; `frames` counts on. */
  | { format: "mp3"; seconds: number; frames: Mp3Frames };

const ascii = (b: Uint8Array, i: number, text: string) =>
  [...text].every((c, n) => b[i + n] === c.charCodeAt(0));

/** PCM or float WAV, with a format the bytes can't lie about: its rate must match its layout. */
function wav(b: Uint8Array, size: number): Probed | "more" | null {
  if (!ascii(b, 8, "WAVE")) return null;
  const view = new DataView(b.buffer, b.byteOffset, b.byteLength);
  let byteRate = 0;
  for (let at = 12; ; ) {
    if (at + 8 > b.length) return "more";
    const id = String.fromCharCode(...b.subarray(at, at + 4));
    const length = view.getUint32(at + 4, true);
    if (id === "fmt ") {
      if (at + 24 > b.length) return "more";
      const format = view.getUint16(at + 8, true);
      const channels = view.getUint16(at + 10, true);
      const rate = view.getUint32(at + 12, true);
      const bits = view.getUint16(at + 22, true);
      byteRate = view.getUint32(at + 16, true);
      if (
        ![1, 3, 0xfffe].includes(format) ||
        channels < 1 ||
        channels > 8 ||
        rate < 8000 ||
        rate > 192_000 ||
        ![8, 16, 24, 32].includes(bits) ||
        byteRate !== (rate * channels * bits) / 8
      )
        return null;
    }
    if (id === "data")
      // The data chunk's own size may be a placeholder; the body can't hold more than what's left.
      return byteRate ? { format: "wav", seconds: (size - at - 8) / byteRate } : null;
    at += 8 + length + (length & 1);
  }
}

/**
 * What the first bytes of an upload of `size` bytes say it is: MP3 or WAV with its length, "more"
 * when they don't say yet, or null for anything else, which Takeaway's apps never send.
 */
export function probe(prefix: Uint8Array, size: number): Probed | "more" | null {
  const whole = prefix.length >= size;
  if (prefix.length < 12) return whole ? null : "more";
  if (ascii(prefix, 0, "RIFF")) {
    const found = wav(prefix, size);
    return found === "more" && (whole || prefix.length >= MAX_PREFIX_BYTES) ? null : found;
  }
  const frames = new Mp3Frames();
  frames.feed(prefix);
  // An MP3 starts with its tag or its first frame; anything before that isn't one of ours.
  if (frames.junkBeforeFirst) return null;
  if (!frames.frames)
    return whole || prefix.length >= MAX_PREFIX_BYTES ? null : "more";
  return { format: "mp3", seconds: (size * 8) / (frames.kbps * 1000), frames };
}
