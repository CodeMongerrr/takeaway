import {
  type Allowance,
  type AppApiRpc,
  type LedgerMessage,
  type Refused,
} from "./platform";
import { transcriptionError } from "./recordings";
import { SONIOX_MODEL } from "./soniox";

export const platform = (env: Env) => env.PLATFORM as unknown as AppApiRpc;

/** What the operator is told to look at. Platform emails each at most once an hour. */
export type AlertKind =
  /** A recording didn't transcribe: Soniox refused the upload or the job, the job failed, or the transcript couldn't be read. */
  | "soniox_failed"
  /** A job wasn't finished in time, Soniox slow or every poll failing. */
  | "soniox_timeout"
  /** The sweep found recordings or jobs a request never deleted. */
  | "soniox_leftovers"
  /** The sweep couldn't list or delete them. */
  | "soniox_cleanup_failed"
  /** A piece was re-run free more than any real use would: possible abuse, never shown to the person. */
  | "rerun_cap"
  /** Platform wouldn't cover a free re-run inside its key memory: past its 60-piece ceiling. */
  | "rerun_not_covered"
  /** A bill or zero report still unsent after 10 days: given up, since Platform forgets usage ids at 15. */
  | "send_given_up";

/**
 * Tells the operator through Platform (v0.19). Never a secret, a person's words or who they are.
 * Never rejects, so it can't fail a request; a copy without Platform, or one older than alert, skips it.
 */
export const alert = (
  env: Env,
  kind: AlertKind,
  detail?: Record<string, unknown>,
): Promise<void> => {
  // In the Worker's own log too, by kind only: never anything about the person.
  console.warn(`alert ${kind}`);
  return env.PLATFORM
    ? Promise.resolve()
        .then(() => platform(env).alert(kind, detail))
        .catch(() => {})
    : Promise.resolve();
};

/** The usage and event messages of a recorded piece Soniox finished. */
export function recordedMessages(
  env: Env,
  userId: string,
  key: string | undefined,
  durationMs: number,
  ref: string,
  hold?: string,
): LedgerMessage[] {
  const at = new Date().toISOString();
  return [
    {
      v: 1,
      kind: "usage",
      // The try's fixed name, so a repeat is dropped by Platform.
      id: key ?? crypto.randomUUID(),
      app: "takeaway",
      userId,
      metric: "transcribe_batch_seconds",
      // Up, and at least a second for any work Soniox did: never a free piece by rounding.
      quantity: durationMs > 0 ? Math.max(1, Math.ceil(durationMs / 1000)) : 0,
      at,
      ref,
      feature: "recorded_transcript",
      provider: "soniox",
      model: env.SONIOX_MODEL || SONIOX_MODEL,
      units: { audio_seconds: durationMs / 1000 },
      ...(hold ? { hold } : {}),
    },
    {
      v: 1,
      kind: "event",
      // One per meeting, not per piece: an hour's 60 pieces are one recording to the ledger.
      id: ref
        ? `${ref}:recorded`
        : key
          ? `${key}:recorded`
          : crypto.randomUUID(),
      app: "takeaway",
      userId,
      type: "meeting.recorded",
      at,
      subject: { type: "meeting", id: ref },
    },
  ];
}

export const meetingRef = (query: URLSearchParams) => {
  const meeting = query.get("meeting_id") ?? "";
  return /^[\w-]{1,64}$/.test(meeting) ? meeting : undefined;
};

/** Waits before asking again while Platform says busy: about 15 s in all, then a quiet 503. */
const BUSY_RETRY_MS = [1000, 2000, 4000, 8000];

/**
 * Platform's plan and spend checks before a recording goes to Soniox, holding `quantity` seconds
 * for it. Null on a copy without Platform, or with one older than admitWork, which goes ahead on
 * the operator's own key. No hold in the answer means a Platform from before v0.18.
 *
 * A piece that fails after a hold ends it with endHold.
 */
export async function admitRecording(
  req: Request,
  env: Env,
  token: string,
  quantity: number,
  /** The piece's fixed name: the same one always gets the same hold back (v0.24). */
  key?: string,
  /** A free re-run of a piece Platform already billed: checked, covered, held nothing (v0.26). */
  rerun = false,
  /** A new try of a recording Platform already admitted under this key: no plan needed (v0.26). */
  retryOf?: string,
): Promise<{ ok: true; hold?: string; covered?: boolean } | Refused | null> {
  if (!env.PLATFORM) return null;
  const admit = () =>
    platform(env).admitWork(token, {
      feature: "recorded_transcript",
      waiting: false,
      ref: meetingRef(new URL(req.url).searchParams),
      limit: "transcribe_seconds",
      quantity,
      // So Platform holds the most the piece can cost on the spend ceilings too (v0.19).
      provider: "soniox",
      model: env.SONIOX_MODEL || SONIOX_MODEL,
      ...(key ? { key } : {}),
      ...(rerun ? { rerun: true } : {}),
      ...(retryOf ? { retryOf } : {}),
    });
  try {
    // busy: two of this person's pieces are already held. One finishes soon, so wait here.
    let answer = await admit();
    for (const wait of BUSY_RETRY_MS) {
      if (answer.ok || answer.reason !== "busy") break;
      await new Promise((done) => setTimeout(done, wait));
      answer = await admit();
    }
    return answer;
  } catch (e) {
    // Only a missing method means an older Platform. Anything else must not let work through.
    if (String(e).includes("does not implement")) return null;
    throw e;
  }
}

/** Ends a failed piece's hold: a zero usage report bills nothing and never pauses anyone (v0.18). */
export function endHold(
  req: Request,
  env: Env,
  userId: string,
  hold: string,
  key?: string,
): Promise<unknown> {
  return zeroReport(
    env,
    userId,
    hold,
    meetingRef(new URL(req.url).searchParams),
    key,
  );
}

/** A zero usage report carrying `hold`: bills nothing and ends the hold at once (v0.25). */
export function zeroReport(
  env: Env,
  userId: string,
  hold: string,
  ref?: string,
  key?: string,
): Promise<boolean> {
  const body: LedgerMessage = {
    v: 1,
    kind: "usage",
    // Never the try's own name: a retry that then works must still be billed under it.
    id: key ? `${key}:0` : crypto.randomUUID(),
    app: "takeaway",
    userId,
    metric: "transcribe_batch_seconds",
    quantity: 0,
    at: new Date().toISOString(),
    ref,
    feature: "recorded_transcript",
    provider: "soniox",
    model: env.SONIOX_MODEL || SONIOX_MODEL,
    units: { audio_seconds: 0 },
    hold,
  };
  return twice(() => env.PLATFORM_LEDGER.send(body)).then(
    () => true,
    (e) => (console.error("ledger send failed", e), false),
  );
}

/** Platform's refusal, in the answers the apps already know. */
export function refusedResponse(
  refused: Refused,
  pool: Pool = "transcribe_seconds",
): Response {
  const ai = pool === "ai_tokens";
  // The trial pool's day ends at the next UTC midnight.
  const midnight = (Math.floor(Date.now() / 86_400_000) + 1) * 86_400_000;
  const untilMidnight = {
    "Retry-After": String(Math.ceil((midnight - Date.now()) / 1000)),
  };
  // No plan has a daily limit (owner's rule), and no person is paused for the day (v0.31). A
  // daily refusal from an older Platform is answered as the trial pool's on a trial, else busy.
  let reason = refused.reason;
  if ((reason as string) === "daily_limit") {
    const tier = refused.allowance?.trial?.tier;
    reason = tier && tier !== "none" ? "trial_paused" : "app_paused";
    console.error(`platform sent a daily_limit refusal; answered as ${reason}`);
  }
  switch (reason) {
    case "signed_out":
      return signIn();
    case "no_plan":
    case "limit":
      return Response.json(
        {
          error: "limit_reached",
          reason,
          plan: refused.allowance?.plan ?? "none",
          ranOut: refused.ranOut ?? pool,
          resetsAt: refused.resetsAt,
          ...(refused.checkoutUrl ? { checkoutUrl: refused.checkoutUrl } : {}),
          ...(ai ? {} : { kind: "out_of_hours" }),
        },
        { status: 402 },
      );
    // Platform's backstop on the whole app's spend: busy, not the person's doing, never a limit
    // or a plan to buy. An older Platform's personal pause is answered the same way.
    case "app_paused":
    case "paused": {
      const message = `${ai ? "the model" : "transcription"} is busy, try again shortly`;
      const headers = { "Retry-After": "60" };
      return ai
        ? new Response(message, { status: 503, headers })
        : transcriptionError("provider_down", 503, message, { headers });
    }
    case "trial_paused":
      // Every trial's pool for today: the apps say so, with the time it ends.
      return Response.json(
        {
          error: reason,
          resetsAt: new Date(midnight).toISOString(),
          ...(ai ? {} : { kind: "paused" }),
        },
        { status: 503, headers: untilMidnight },
      );
    case "rate_limited": {
      const message = "too many requests, wait a minute and try again";
      const headers = { "Retry-After": "60" };
      return ai
        ? new Response(message, { status: 429, headers })
        : transcriptionError("rate_limited", 429, message, { headers });
    }
    default: {
      // unavailable, no_route, and busy once the retries are spent: the same 503 the apps retry
      const message = `${ai ? "the model" : "transcription"} is unavailable, try again`;
      const headers = { "Retry-After": "60" };
      return ai
        ? new Response(message, { status: 503, headers })
        : transcriptionError(
            reason === "no_route" ? "no_route" : "provider_down",
            503,
            message,
            { headers },
          );
    }
  }
}

/** One retry for a ledger send. At-least-once is fine: the platform drops repeats by id. */
export const twice = <T>(send: () => Promise<T>) => send().catch(() => send());

export type Pool = "transcribe_seconds" | "ai_tokens";

/**
 * Platform's allowance as the apps get it. No plan has a daily limit (owner's rule), so a daily
 * field, should Platform ever send one, is dropped and logged, never counted or shown.
 */
export function monthly(allowance: Allowance): Allowance {
  if (!("today" in allowance)) return allowance;
  console.error("platform sent a daily allowance field; ignored");
  const { today: _, ...rest } = allowance as Allowance & { today?: unknown };
  return rest;
}

/** Out of this period's allowance. */
export function spent(allowance: Allowance, pool: Pool): boolean {
  return (allowance.remaining[pool] ?? 0) <= 0;
}

/** The plan ran out: say what ran out, when it comes back, and where to buy more. */
export function limitReached(
  env: Env,
  allowance: Allowance,
  ranOut: Pool,
): Response {
  const noPlan = !allowance.plan || allowance.plan === "none";
  return Response.json(
    {
      error: "limit_reached",
      reason: noPlan ? "no_plan" : "limit",
      plan: allowance.plan,
      ranOut,
      resetsAt: allowance.period.end,
      // Nothing higher to buy on the top plan, so no link there.
      ...(allowance.plan === "heavy"
        ? {}
        : {
            checkoutUrl: new URL(
              "/billing/checkout?app=takeaway",
              env.PLATFORM_ISSUER,
            ).href,
          }),
    },
    { status: 402 },
  );
}

export const signIn = () =>
  new Response("sign in again", {
    status: 401,
    headers: { "WWW-Authenticate": 'Bearer error="invalid_token"' },
  });

/** The per-person request cap, or the Durable Object's own count, says wait a minute. */
export const tooMany = () =>
  transcriptionError(
    "rate_limited",
    429,
    "too many requests, wait a minute and try again",
    {
      headers: { "Retry-After": "60" },
    },
  );

/** 411 without a Content-Length, 413 over `max`, so nothing unbounded is read into memory. */
export function unboundedBody(req: Request, max: number): Response | undefined {
  const size = Number(req.headers.get("content-length") ?? NaN);
  if (!Number.isSafeInteger(size) || size < 0)
    return new Response("send the request with a Content-Length", {
      status: 411,
    });
  if (size > max)
    return new Response("the request is too large", { status: 413 });
}
