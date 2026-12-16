// One record per named piece, in its owner's Durable Object: the single source of truth for
// whether a piece runs, what it holds, what it bills and whether its transcript can still be read.
// Requests only claim and view a piece; nothing but settle() ends a hold or bills.
//
//   uploading ─▶ running ─▶ done ─▶ delivered ─▶ gone
//       │            │        └──────────────────▶ gone   (transcript dropped unread)
//       └────────────┴─▶ failed                           (nothing billed, hold ended at zero)
//
// failed starts a new try (`<key>.rN`) with a fresh hold. gone after billing re-runs the same try
// free, at most FREE_RERUNS times, so a transcript the person never got is never paid for twice.
import { recordedMessages, twice, zeroReport } from "./metering";
import { SONIOX, SONIOX_CALL_MS, removeAtSoniox } from "./soniox";

export type PieceState =
  | "uploading"
  | "running"
  | "done"
  | "delivered"
  | "failed"
  | "gone";

export interface PieceRecord {
  user: string;
  /** The app's name for the piece; the try's Platform key is attemptId(key, n). */
  key: string;
  n: number;
  /** Held seconds, fixed when the piece is first seen: the name binds its bytes. */
  seconds: number;
  ref: string;
  state: PieceState;
  hold?: string;
  /** This try re-runs work already billed, so it holds and bills nothing. */
  free?: boolean;
  freeRuns: number;
  soniox?: { job: string; file: string };
  /** While uploading: when the uploading request started, and how long it may take. */
  lease?: number;
  leaseMs: number;
  durationMs?: number;
  /** This try's usage is on the ledger: set only once the send succeeded. */
  billed?: boolean;
  at: number;
  doneAt?: number;
  deliveredAt?: number;
}

export type Claim =
  | { act: "run"; id: string; free: boolean; hold?: string }
  | { act: "wait"; id: string };

/** A job Soniox hasn't finished by then is cancelled, and nothing is billed. */
export const JOB_CANCEL_MS = 2 * 3600_000;
/** A finished transcript nobody has read is dropped then, making its piece free to re-run. */
export const UNDELIVERED_KEEP_MS = 2 * 3600_000;
/** A read transcript stays this long, for an answer lost on the way. */
export const DELIVERED_KEEP_MS = 10 * 60_000;
/** Free re-runs of a piece whose transcript was dropped after billing. */
export const FREE_RERUNS = 2;
/** Past Platform's 30-day memory of keys, so a forgotten try is never re-admitted unheld. */
export const PIECE_TTL_MS = 31 * 86_400_000;
/** How often the alarm settles pieces still under way. */
export const SETTLE_EVERY_MS = 5 * 60_000;

/** Platform's key for try `n` of a piece. */
export const attemptId = (key: string, n: number) => (n ? `${key}.r${n}` : key);
/** The piece's own name, from a try's key. */
export const pieceOf = (id: string) => id.replace(/\.r\d+$/, "");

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

async function save(ctx: Ctx, record: PieceRecord) {
  await ctx.storage.put(name(record.key), record);
  if (ACTIVE.includes(record.state) && (await ctx.storage.getAlarm()) === null)
    await ctx.storage.setAlarm(Date.now() + SETTLE_EVERY_MS);
}

/** The current try of a piece, if `id` names it. */
async function current(ctx: Ctx, id: string) {
  const record = await ctx.storage.get<PieceRecord>(name(pieceOf(id)));
  return record && attemptId(record.key, record.n) === id ? record : undefined;
}

/**
 * A request with a piece's audio asks to run it. It runs when nothing for the piece is under
 * way, or the request uploading it ran past its lease; else it waits on the record. Storage only,
 * so no other call for this user runs in between.
 */
export async function claim(
  ctx: Ctx,
  input: {
    user: string;
    key: string;
    seconds: number;
    ref: string;
    leaseMs: number;
  },
): Promise<Claim> {
  const now = Date.now();
  const last = await ctx.storage.get<PieceRecord>(name(input.key));
  const begin = (n: number, free: boolean): PieceRecord => ({
    user: input.user,
    key: input.key,
    n,
    seconds: last?.seconds ?? input.seconds,
    ref: last?.ref ?? input.ref,
    state: "uploading",
    free,
    freeRuns: (last?.freeRuns ?? 0) + (free ? 1 : 0),
    lease: now,
    leaseMs: input.leaseMs,
    billed: free,
    at: now,
  });
  let next: PieceRecord;
  if (!last) next = begin(0, false);
  else if (last.state === "uploading") {
    if (now - (last.lease ?? 0) < last.leaseMs)
      return { act: "wait", id: attemptId(last.key, last.n) };
    // Its uploader is gone: take the try over, hold and all.
    next = { ...last, lease: now, leaseMs: input.leaseMs };
  } else if (last.state === "failed" && !last.free)
    next = begin(last.n + 1, false);
  else if (last.state === "gone" || last.state === "failed")
    // Owed a transcript already paid for: re-run free, a bounded number of times.
    next =
      last.freeRuns < FREE_RERUNS
        ? begin(last.n, true)
        : begin(last.n + 1, false);
  else return { act: "wait", id: attemptId(last.key, last.n) };
  await save(ctx, next);
  return {
    act: "run",
    id: attemptId(next.key, next.n),
    free: !!next.free,
    ...(next.hold ? { hold: next.hold } : {}),
  };
}

/** Platform held the try. False when the try is no longer this request's to run. */
export async function admitted(ctx: Ctx, id: string, hold?: string) {
  const record = await current(ctx, id);
  if (record?.state !== "uploading") return false;
  if (hold) await save(ctx, { ...record, hold });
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

/** The uploading request failed before Soniox had a job: the try ends, its hold at zero. */
export async function uploadFailed(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (record?.state === "uploading") await fail(ctx, record);
}

/** The transcript reached a request. The first read starts the keep for lost answers. */
export async function delivered(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (record?.state === "done")
    await save(ctx, { ...record, state: "delivered", deliveredAt: Date.now() });
}

/** Soniox no longer has the transcript of a finished try. */
export async function lost(ctx: Ctx, id: string) {
  const record = await current(ctx, id);
  if (record && (record.state === "done" || record.state === "delivered"))
    await save(ctx, { ...record, state: "gone", soniox: undefined });
}

/** The try ends with nothing billed: its hold ends at zero, and the next try is new. */
async function fail(ctx: Ctx, record: PieceRecord) {
  const id = attemptId(record.key, record.n);
  // Best effort: a hold whose zero report is lost runs out by itself at Platform.
  if (record.hold && !record.billed && !record.free)
    await zeroReport(ctx.env, record.user, record.hold, record.ref, id);
  await save(ctx, {
    ...record,
    state: "failed",
    soniox: undefined,
    lease: undefined,
  });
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
  let record = await ctx.storage.get<PieceRecord>(name(key));
  if (!record) return undefined;
  const now = Date.now();
  if (
    record.state === "uploading" &&
    now - (record.lease ?? 0) >= record.leaseMs
  ) {
    await fail(ctx, record);
    return ctx.storage.get<PieceRecord>(name(key));
  }
  if (record.state === "running" && record.soniox) {
    const res = await sonioxGet(env, `transcriptions/${record.soniox.job}`);
    const job = res?.ok
      ? await res
          .json<{ status: string; audio_duration_ms?: number }>()
          .catch(() => undefined)
      : undefined;
    if (job?.status === "completed") {
      record = {
        ...record,
        state: "done",
        durationMs: job.audio_duration_ms ?? 0,
        doneAt: now,
      };
      await save(ctx, record);
      // The audio leaves Soniox the moment the job ends; the transcript waits for the app.
      await removeAtSoniox(env, `files/${record.soniox!.file}`);
    } else if (job?.status === "error" || res?.status === 404) {
      await removeAtSoniox(env, `files/${record.soniox.file}`);
      await removeAtSoniox(env, `transcriptions/${record.soniox.job}`);
      await fail(ctx, record);
      return ctx.storage.get<PieceRecord>(name(key));
    } else if (job && now - record.at > JOB_CANCEL_MS) {
      // Still queued or running after 2 h, by Soniox's own answer: cancel it, bill nothing.
      if (await removeAtSoniox(env, `transcriptions/${record.soniox.job}`)) {
        await removeAtSoniox(env, `files/${record.soniox.file}`);
        await fail(ctx, record);
        return ctx.storage.get<PieceRecord>(name(key));
      }
    }
  }
  if (
    (record.state === "done" || record.state === "delivered") &&
    !record.billed
  ) {
    const id = attemptId(record.key, record.n);
    const messages = recordedMessages(
      env,
      record.user,
      id,
      record.durationMs ?? 0,
      record.ref,
      record.hold,
    );
    // Billed only once the send went through; a repeat is dropped by its id.
    const sent = await twice(() =>
      env.PLATFORM_LEDGER.sendBatch(messages.map((body) => ({ body }))),
    )
      .then(() => true)
      .catch((e) => (console.error("ledger send failed", e), false));
    if (sent) {
      record = { ...record, billed: true };
      await save(ctx, record);
    }
  }
  const unread =
    record.state === "done" &&
    now - (record.doneAt ?? now) > UNDELIVERED_KEEP_MS;
  const read =
    record.state === "delivered" &&
    now - (record.deliveredAt ?? now) > DELIVERED_KEEP_MS;
  // Only once billed: until then the transcript is the proof of work kept for the next send.
  if ((unread || read) && record.billed && record.soniox) {
    if (await removeAtSoniox(env, `transcriptions/${record.soniox.job}`)) {
      record = { ...record, state: "gone", soniox: undefined };
      await save(ctx, record);
    }
  }
  return record;
}

/** The alarm: settle every piece under way, and forget finished ones past PIECE_TTL_MS. */
export async function settleAll(ctx: Ctx): Promise<boolean> {
  const now = Date.now();
  const pieces = await ctx.storage.list<PieceRecord>({ prefix: "piece:" });
  let active = false;
  const old: string[] = [];
  for (const [stored, record] of pieces) {
    if (ACTIVE.includes(record.state)) {
      const settled = await settle(ctx, record.key).catch(() => record);
      active ||= !!settled && ACTIVE.includes(settled.state);
    } else if (now - record.at > PIECE_TTL_MS) old.push(stored);
  }
  for (let i = 0; i < old.length; i += 128)
    await ctx.storage.delete(old.slice(i, i + 128));
  return active;
}
