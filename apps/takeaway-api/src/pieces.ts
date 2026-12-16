// One record per named piece, in its owner's Durable Object: the single source of truth for
// whether a piece runs, what it holds, what it bills and whether its transcript can still be read.
// Requests only claim and view a piece; nothing but this module ends a hold or bills.
//
//   uploading ─▶ running ─▶ done ─▶ delivered ─▶ spent   (read, then dropped: Retranscribe is new work)
//       │            │        └──────────────────▶ lost    (billed, dropped unread: re-runs free)
//       └────────────┴─▶ failed                            (nothing billed: the next try is new)
//
// A free re-run (of a lost piece) goes through Platform like any run, under the billed try's key
// with `rerun`, and bills nothing; if it fails, the piece is lost again, with nothing used up.
// Every write re-reads the record and bumps its version, so nothing read before network I/O is
// ever written back over a newer state.
import { alert, recordedMessages, twice, zeroReport } from "./metering";
import { SONIOX, SONIOX_CALL_MS, removeAtSoniox } from "./soniox";

export type PieceState =
  | "uploading"
  | "running"
  | "done"
  | "delivered"
  | "failed"
  | "lost"
  | "spent";

export interface PieceRecord {
  /** Bumped on every write; a write planned before an await checks it hasn't moved. */
  v: number;
  user: string;
  /** The app's name for the piece; the try's Platform key is attemptId(key, n). */
  key: string;
  n: number;
  /** Held seconds, fixed when the piece is first seen: the name binds its bytes. */
  seconds: number;
  ref: string;
  state: PieceState;
  hold?: string;
  /** This run re-runs a lost piece already billed: Platform covers it, and it bills nothing. */
  free?: boolean;
  /**
   * The failed try this one retries: the same recording, so Platform lets it in on that try's
   * standing, without a plan (a meeting at a trial's end still transcribes). Platform v0.28 takes
   * each try as a retryOf once and at most 10 new tries per piece; past that it is new work, and
   * with no plan the person sees the usual out-of-hours answer.
   */
  retryOf?: string;
  /** The piece's size in bytes, fixed when first seen: a free re-run must send the same audio. */
  size?: number;
  /** A zero report this try still owes Platform: sent again by settle() until it goes through. */
  zeroPending?: boolean;
  /** When each free re-run started, for the abuse guard. */
  reruns?: number[];
  soniox?: { job: string; file: string };
  /** While uploading: when the uploading request started, and how long it may take. */
  lease?: number;
  leaseMs: number;
  durationMs?: number;
  /** This try's usage is on the ledger: set only once the send succeeded. */
  billed?: boolean;
  /** Soniox no longer has the transcript of this finished try: lost once it's billed. */
  missing?: boolean;
  at: number;
  doneAt?: number;
  deliveredAt?: number;
}

export type Claim =
  /** retryOf: the failed try this one retries, which Platform knows (v0.28: once per try). */
  | { act: "run"; id: string; free: boolean; retryOf?: string }
  | { act: "wait"; id: string }
  /**
   * busy: the last try's bill isn't out yet, so a Retranscribe waits. capped: the abuse guard on
   * free re-runs (never a limit a person sees; the app just tries again later). mismatch: a free
   * re-run whose audio isn't the piece's.
   */
  | { act: "refuse"; id: string; why: "busy" | "capped" | "mismatch" };

/** A job Soniox hasn't finished by then is cancelled, and nothing is billed. */
export const JOB_CANCEL_MS = 2 * 3600_000;
/** A finished transcript nobody has read is dropped then, making its piece free to re-run. */
export const UNDELIVERED_KEEP_MS = 2 * 3600_000;
/** A read transcript stays this long, for an answer lost on the way. */
export const DELIVERED_KEEP_MS = 10 * 60_000;
/** Free re-runs of one lost piece an hour: unlimited over time, never a loop. */
export const RERUNS_PER_PIECE_A_DAY = 24;
/** And across all of a person's pieces: far above 8 hours of meetings on flaky Wi-Fi. */
export const RERUNS_PER_USER_A_DAY = 2000;
/** Past Platform's 30-day memory of keys, so a forgotten try is never re-admitted unheld. */
export const PIECE_TTL_MS = 45 * 86_400_000;
/** How often the alarm settles pieces still under way. */
export const SETTLE_EVERY_MS = 5 * 60_000;

/** Platform's key for try `n` of a piece. */
export const attemptId = (key: string, n: number) => (n ? `${key}.r${n}` : key);
/** The piece's own name, from a try's key. */
export const pieceOf = (id: string) => id.replace(/\.r\d+$/, "");
/** The hold Platform gives a try's key (v0.24). */
export const holdOf = (id: string) => `hold_k_${id}`;

const ACTIVE: readonly PieceState[] = [
  "uploading",
  "running",
  "done",
  "delivered",
];

/** The Durable Object's storage, env and a per-piece lock, which settle() runs under. */
export interface Ctx {
  storage: DurableObjectStorage;
  env: Env;
  locks: Map<string, Promise<unknown>>;
}

const name = (key: string) => `piece:${key}`;
/** Still something to settle: a run under way, a transcript waiting, or a zero report owed. */
const busy = (record: PieceRecord) =>
  ACTIVE.includes(record.state) || !!record.zeroPending;

/**
 * Writes the record over the stored one, bumping the version. Storage calls only, so nothing
 * else for this user runs between a caller's read and this write.
 */
async function save(ctx: Ctx, record: Omit<PieceRecord, "v"> & { v?: number }) {
  const stored = await ctx.storage.get<PieceRecord>(name(record.key));
  const next = { ...record, v: (stored?.v ?? 0) + 1 } as PieceRecord;
  await ctx.storage.put(name(record.key), next);
  if (busy(next) && (await ctx.storage.getAlarm()) === null)
    await ctx.storage.setAlarm(Date.now() + SETTLE_EVERY_MS);
  return next;
}

/**
 * Applies `change` to the record as stored now, if it is still the version `seen` was read at.
 * For writes planned before network I/O: a record that moved meanwhile is left as it is.
 */
async function update(
  ctx: Ctx,
  seen: PieceRecord,
  change: (record: PieceRecord) => Omit<PieceRecord, "v">,
) {
  const now = await ctx.storage.get<PieceRecord>(name(seen.key));
  if (!now || now.v !== seen.v) return now;
  return save(ctx, change(now));
}

/** The current try of a piece, if `id` names it. */
async function current(ctx: Ctx, id: string) {
  const record = await ctx.storage.get<PieceRecord>(name(pieceOf(id)));
  return record && attemptId(record.key, record.n) === id ? record : undefined;
}

const today = (times: number[] | undefined, now: number) =>
  (times ?? []).filter((t) => now - t < 86_400_000);

/**
 * A request with a piece's audio asks to run it. It runs when nothing for the piece is under way
 * or worth reading, or the request uploading it ran past its lease; else it waits on the record.
 * `retranscribe` is the person asking for a new transcript of a piece already read, which is new
 * work. Storage only, so no other call for this user runs in between.
 */
export async function claim(
  ctx: Ctx,
  input: {
    user: string;
    key: string;
    seconds: number;
    size?: number;
    ref: string;
    leaseMs: number;
    retranscribe?: boolean;
  },
): Promise<Claim> {
  const now = Date.now();
  const last = await ctx.storage.get<PieceRecord>(name(input.key));
  const begin = (n: number, free: boolean, retryOf?: string) =>
    save(ctx, {
      retryOf,
      user: input.user,
      key: input.key,
      n,
      seconds: last?.seconds ?? input.seconds,
      size: last?.size ?? input.size,
      ref: last?.ref ?? input.ref,
      state: "uploading",
      free,
      reruns: free ? [...today(last?.reruns, now), now] : last?.reruns,
      lease: now,
      leaseMs: input.leaseMs,
      billed: free,
      at: now,
    });
  const run = (record: PieceRecord): Claim => ({
    act: "run",
    id: attemptId(record.key, record.n),
    free: !!record.free,
    ...(record.retryOf ? { retryOf: record.retryOf } : {}),
  });
  if (!last) return run(await begin(0, false));
  const id = attemptId(last.key, last.n);
  switch (last.state) {
    case "uploading":
      if (now - (last.lease ?? 0) < last.leaseMs) return { act: "wait", id };
      // Its uploader is gone: take the try over, hold and all.
      return run(
        await save(ctx, { ...last, lease: now, leaseMs: input.leaseMs }),
      );
    case "running":
      return { act: "wait", id };
    case "done":
    case "delivered":
      if (!input.retranscribe) return { act: "wait", id };
      // Never past a try whose bill isn't out: settle() sends it, then the Retranscribe runs.
      return last.billed
        ? run(await begin(last.n + 1, false))
        : { act: "refuse", id, why: "busy" };
    case "failed":
      if (!last.free) return run(await begin(last.n + 1, false, id));
    // A free re-run that failed is still owed: as for lost.
    // falls through
    case "lost":
    case "spent": {
      if (input.retranscribe) return run(await begin(last.n + 1, false));
      // Owed: its transcript is gone, read or not, and the person never asked for new work. Free,
      // for the same audio only, under an abuse guard no real use comes near.
      if (
        (last.size !== undefined && input.size !== last.size) ||
        input.seconds !== last.seconds
      )
        return { act: "refuse", id, why: "mismatch" };
      const everyone = today(await ctx.storage.get<number[]>("reruns"), now);
      if (
        today(last.reruns, now).length >= RERUNS_PER_PIECE_A_DAY ||
        everyone.length >= RERUNS_PER_USER_A_DAY
      )
        return { act: "refuse", id, why: "capped" };
      await ctx.storage.put("reruns", [...everyone, now]);
      return run(await begin(last.n, true));
    }
  }
}

/** Platform held the try. False when the try is no longer this request's to run. */
export async function admitted(ctx: Ctx, id: string, hold?: string) {
  const record = await current(ctx, id);
  if (record?.state !== "uploading") return false;
  if (hold && !record.free) await save(ctx, { ...record, hold });
  return true;
}

/** Soniox has the job. False when the try ended meanwhile, so the caller deletes what it made. */
export async function started(
  ctx: Ctx,
  id: string,
  soniox: { job: string; file: string },
) {
  const record = await current(ctx, id);
  if (record?.state !== "uploading") return false;
  await save(ctx, { ...record, state: "running", soniox, lease: undefined });
  return true;
}

/** The uploading request failed before Soniox had a job: the run ends, its hold at zero. */
export async function uploadFailed(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (record?.state === "uploading") await fail(ctx, record);
}

/**
 * A request's admit threw, or Platform held a try this request no longer runs: end what it may
 * have held, by the hold's derived name, unless a run of that try is still under way or billed.
 */
export async function abandon(ctx: Ctx, id: string, hold = holdOf(id)) {
  const record = await ctx.storage.get<PieceRecord>(name(pieceOf(id)));
  const mine = !!record && attemptId(record.key, record.n) === id;
  if (mine && record!.state === "uploading")
    return fail(ctx, { ...record!, hold: record!.hold ?? hold });
  if (mine && (record!.state !== "failed" || record!.free)) return;
  // A zero report on a hold that never existed, or already ended, is harmless.
  if (record) await zeroReport(ctx.env, record.user, hold, record.ref, id);
}

/** The transcript reached a request. The first read starts the keep for lost answers. */
export async function delivered(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (record?.state === "done")
    await save(ctx, { ...record, state: "delivered", deliveredAt: Date.now() });
}

/** Where a billed try whose transcript is gone ends: spent once read, lost if never. */
const gone = (
  record: PieceRecord,
): Pick<PieceRecord, "state" | "soniox" | "missing"> => ({
  state: record.state === "delivered" ? "spent" : "lost",
  soniox: undefined,
  missing: undefined,
});

/**
 * Soniox no longer has the transcript of a finished try. Billed first, always: until the send
 * has gone through, the piece only notes it, and settle() bills it, then marks it gone.
 */
export async function lost(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (!record || (record.state !== "done" && record.state !== "delivered"))
    return;
  if (!record.billed) await save(ctx, { ...record, missing: true });
  else await save(ctx, { ...record, ...gone(record) });
}

/**
 * The run ends with nothing billed. A paid try fails, its hold ended at zero, and the next try is
 * new. A free re-run goes back to lost: it used nothing up, and the piece stays owed.
 */
async function fail(ctx: Ctx, record: PieceRecord) {
  const id = attemptId(record.key, record.n);
  const owesZero = !!record.hold && !record.billed && !record.free;
  // A free re-run that failed goes back to where it came from, still owed.
  const back = record.free ? (record.deliveredAt ? "spent" : "lost") : "failed";
  await save(ctx, {
    ...record,
    state: back,
    free: undefined,
    soniox: undefined,
    lease: undefined,
    zeroPending: owesZero,
  });
  if (owesZero) await sendZero(ctx, record.key, id);
}

/** Sends a failed try's zero report; only once it went through does the try stop owing it. */
async function sendZero(ctx: Ctx, key: string, id: string) {
  const record = await ctx.storage.get<PieceRecord>(name(key));
  if (!record?.zeroPending || !record.hold) return;
  const sent = await zeroReport(
    ctx.env,
    record.user,
    record.hold,
    record.ref,
    id,
  );
  const now = await ctx.storage.get<PieceRecord>(name(key));
  if (sent && now && now.n === record.n && now.zeroPending)
    await save(ctx, { ...now, zeroPending: undefined });
}

const sonioxGet = (env: Env, path: string) =>
  fetch(`${SONIOX}/${path}`, {
    headers: { authorization: `Bearer ${env.SONIOX_API_KEY}` },
    signal: AbortSignal.timeout(SONIOX_CALL_MS),
  }).catch(() => null);

/**
 * Brings a piece up to date with Soniox, one call at a time per piece: the only place a try
 * ends, bills or drops its transcript. A Soniox answer it couldn't get changes nothing.
 */
export function settle(
  ctx: Ctx,
  key: string,
): Promise<PieceRecord | undefined> {
  const run = (ctx.locks.get(key) ?? Promise.resolve())
    .catch(() => {})
    .then(() => settleNow(ctx, key));
  ctx.locks.set(key, run);
  run
    .finally(() => ctx.locks.get(key) === run && ctx.locks.delete(key))
    .catch(() => {});
  return run;
}

async function settleNow(
  ctx: Ctx,
  key: string,
): Promise<PieceRecord | undefined> {
  const { env } = ctx;
  const read = () => ctx.storage.get<PieceRecord>(name(key));
  let record = await read();
  if (!record) return undefined;
  const now = Date.now();
  if (record.zeroPending) {
    await sendZero(ctx, key, attemptId(record.key, record.n));
    record = (await read()) ?? record;
  }
  if (
    record.state === "uploading" &&
    now - (record.lease ?? 0) >= record.leaseMs
  ) {
    await fail(ctx, record);
    return read();
  }
  if (record.state === "running" && record.soniox) {
    const seen = record;
    const soniox = seen.soniox!;
    const res = await sonioxGet(env, `transcriptions/${soniox.job}`);
    const job = res?.ok
      ? await res
          .json<{ status: string; audio_duration_ms?: number }>()
          .catch(() => undefined)
      : undefined;
    // Whatever Soniox said, only the record as it was then is moved on.
    const unmoved = async () => (await read())?.v === seen.v;
    if (job?.status === "completed") {
      await update(ctx, seen, (r) => ({
        ...r,
        state: "done",
        durationMs: job.audio_duration_ms ?? 0,
        doneAt: now,
      }));
      // The audio leaves Soniox the moment the job ends; the transcript waits for the app.
      await removeAtSoniox(env, `files/${soniox.file}`);
    } else if (job?.status === "error" || res?.status === 404) {
      if (await unmoved()) await fail(ctx, seen);
      await alert(env, "soniox_failed", { step: "job" });
      await removeAtSoniox(env, `files/${soniox.file}`);
      await removeAtSoniox(env, `transcriptions/${soniox.job}`);
      return read();
    } else if (job && now - seen.at > JOB_CANCEL_MS) {
      // Still queued or running after 2 h, by Soniox's own answer: cancel it, bill nothing.
      if (await removeAtSoniox(env, `transcriptions/${soniox.job}`)) {
        await removeAtSoniox(env, `files/${soniox.file}`);
        if (await unmoved()) await fail(ctx, seen);
        await alert(env, "soniox_timeout", { step: "job" });
        return read();
      }
    }
  }
  record = (await read()) ?? record;
  if (
    (record.state === "done" || record.state === "delivered") &&
    !record.billed
  ) {
    const seen = record;
    const id = attemptId(seen.key, seen.n);
    const messages = recordedMessages(
      env,
      seen.user,
      id,
      seen.durationMs ?? 0,
      seen.ref,
      seen.hold,
    );
    // Billed only once the send went through; a repeat is dropped by its id at Platform.
    const sent = await twice(() =>
      env.PLATFORM_LEDGER.sendBatch(messages.map((body) => ({ body }))),
    )
      .then(() => true)
      .catch((e) => (console.error("ledger send failed", e), false));
    const after = await read();
    // Whatever else moved, this try's usage is on the ledger now.
    if (sent && after && after.n === seen.n && !after.billed)
      await save(ctx, { ...after, billed: true });
  }
  record = (await read()) ?? record;
  if (record.missing && record.billed)
    return save(ctx, { ...record, ...gone(record) });
  const unread =
    record.state === "done" &&
    now - (record.doneAt ?? now) > UNDELIVERED_KEEP_MS;
  const stale =
    record.state === "delivered" &&
    now - (record.deliveredAt ?? now) > DELIVERED_KEEP_MS;
  // Only once billed: until then the transcript is the proof of work kept for the next send.
  if ((unread || stale) && record.billed && record.soniox) {
    const seen = record;
    if (await removeAtSoniox(env, `transcriptions/${seen.soniox!.job}`))
      await update(ctx, seen, (r) => ({ ...r, ...gone(r) }));
  }
  return read();
}

/** The alarm: settle every piece under way, and forget finished ones past PIECE_TTL_MS. */
export async function settleAll(ctx: Ctx): Promise<boolean> {
  const now = Date.now();
  const pieces = await ctx.storage.list<PieceRecord>({ prefix: "piece:" });
  let active = false;
  const old: string[] = [];
  for (const [stored, record] of pieces) {
    if (busy(record)) {
      const settled = await settle(ctx, record.key).catch(() => record);
      active ||= !!settled && busy(settled);
    } else if (now - record.at > PIECE_TTL_MS) old.push(stored);
  }
  for (let i = 0; i < old.length; i += 128)
    await ctx.storage.delete(old.slice(i, i + 128));
  return active;
}
