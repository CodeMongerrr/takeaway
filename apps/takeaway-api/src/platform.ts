// The app-facing part of the account service's contract: token checks, sign-outs, the RPC
// shapes and the ledger message.

export type SigningJwk = JsonWebKey & { kid: string };
export type Jwks = { keys: SigningJwk[] };

export interface AccessClaims {
  iss: string;
  sub: string;
  aud: string;
  client_id: string;
  scope: string;
  plan?: string;
  /** The sign-in session this token belongs to. Sign-out revokes it. */
  sid?: string;
  iat: number;
  exp: number;
  jti: string;
}

export class TokenError extends Error {}

const enc = new TextEncoder();
const dec = new TextDecoder();
const ALG = { name: "ECDSA", namedCurve: "P-256" } as const;
const SIG = { name: "ECDSA", hash: "SHA-256" } as const;

export const b64url = (bytes: Uint8Array): string =>
  btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
const fromB64url = (s: string): Uint8Array =>
  Uint8Array.from(atob(s.replace(/-/g, "+").replace(/_/g, "/")), (c) =>
    c.charCodeAt(0),
  );

const keyCache = new Map<string, Promise<CryptoKey>>();
function verifyKey({ kty, crv, x, y, kid }: SigningJwk): Promise<CryptoKey> {
  const id = `${kid}:${x}`;
  let key = keyCache.get(id);
  if (!key) {
    key = crypto.subtle.importKey("jwk", { kty, crv, x, y }, ALG, false, [
      "verify",
    ]);
    keyCache.set(id, key);
  }
  return key;
}

export async function verifyAccessToken(
  token: string,
  opts: {
    jwks: Jwks;
    issuer: string;
    audience: string;
    now?: number;
    leeway?: number;
  },
): Promise<AccessClaims> {
  const parts = token.split(".");
  if (parts.length !== 3) throw new TokenError("malformed");
  let header: { alg?: string; typ?: string; kid?: string };
  let claims: AccessClaims;
  let sig: Uint8Array;
  try {
    header = JSON.parse(dec.decode(fromB64url(parts[0])));
    claims = JSON.parse(dec.decode(fromB64url(parts[1])));
    sig = fromB64url(parts[2]);
  } catch {
    throw new TokenError("malformed");
  }
  if (header.alg !== "ES256" || header.typ !== "at+jwt")
    throw new TokenError("wrong type");
  const jwk = opts.jwks.keys.find((k) => k.kid === header.kid);
  if (!jwk) throw new TokenError("unknown key");
  const ok = await crypto.subtle.verify(
    SIG,
    await verifyKey(jwk),
    sig,
    enc.encode(`${parts[0]}.${parts[1]}`),
  );
  if (!ok) throw new TokenError("bad signature");
  const now = opts.now ?? Math.floor(Date.now() / 1000);
  const leeway = opts.leeway ?? 60;
  if (claims.iss !== opts.issuer) throw new TokenError("wrong issuer");
  if (claims.aud !== opts.audience) throw new TokenError("wrong audience");
  if (typeof claims.exp !== "number" || claims.exp + leeway <= now)
    throw new TokenError("expired");
  if (typeof claims.sub !== "string" || !claims.sub)
    throw new TokenError("no subject");
  return claims;
}

/** Signed out at or sids revoked. Every copy is only kept for 15 minutes, the token lifetime plus margin. */
export interface Revocation {
  signedOutAt: number | null;
  sids: string[];
}

export const REVOCATION_TTL_SECONDS = 15 * 60;

export function isRevoked(
  claims: { iat: number; sid?: string },
  r: Revocation | null | undefined,
): boolean {
  if (!r) return false;
  if (r.signedOutAt !== null && claims.iat < r.signedOutAt) return true;
  return !!claims.sid && r.sids.includes(claims.sid);
}

/** The KV copy, up to about a minute behind. For requests that skip the user's Durable Object. */
export async function revokedInKv(
  kv: KVNamespace,
  claims: { sub: string; iat: number; sid?: string },
): Promise<boolean> {
  return isRevoked(claims, await kv.get<Revocation>(`u:${claims.sub}`, "json"));
}

export interface PlatformHooks {
  deleteUser(
    userId: string,
  ): Promise<{ done: true } | { done: false; retryAfterSeconds?: number }>;
  exportUser(userId: string): Promise<ReadableStream<Uint8Array>>;
  revoke(userId: string, r: Revocation): Promise<void>;
  /** Called by Billing when any of these change, once per team member, possibly twice (v0.25). */
  planChanged?(userId: string, plan: PlanChange): Promise<void>;
}

export interface PlanChange {
  plan: string;
  status: string;
  periodEnd: string;
  teamId?: string;
}

export interface Allowance {
  plan: string;
  status: string;
  period: { start: string; end: string };
  limits: Record<string, number>;
  used: Record<string, number>;
  remaining: Record<string, number>;
  asOf: string;
  /** True only while the person has never held a plan for this app. */
  trialAvailable?: boolean;
  /** On a running trial or one refused at start; absent on plans and trials that ran out. */
  trial?:
    | { tier: "full" }
    | { tier: "small"; growUrl: string }
    | { tier: "none"; why: "disposable" | "used" };
  /** Today's use, on plans with a daily cap. */
  today?: {
    limits: Record<string, number>;
    used: Record<string, number>;
    remaining: Record<string, number>;
    resetsAt: string;
  };
}

/** env.PLATFORM: service platform-metering, entrypoint AppApi, props { app: "takeaway" }. */
export interface AppApiRpc {
  allowance(userId: string): Promise<Allowance>;
  user(
    userId: string,
  ): Promise<{ id: string; email: string; name: string | null } | null>;
  /** `device`: sha256 hex of "takeaway-trial-v1:" + the Mac's IOPlatformUUID, never the raw ID. */
  startTrial(userId: string, opts?: { device?: string }): Promise<Allowance>;
  deleteAccount(accessToken: string): Promise<{ status: "deleting" | "gone" }>;
  checkSession(claims: {
    sub: string;
    sid?: string;
    iat: number;
  }): Promise<{ ok: boolean }>;
  signOutEverywhere(accessToken: string): Promise<void>;
  /** The user's referral link and what it has earned so far. */
  referral(userId: string): Promise<Referral>;
  /** v0.27 §20: the AI assistants this person connected, by their own access token. */
  assistants(accessToken: string): Promise<ConnectedAssistant[] | Refused>;
  /** v0.27 §20: cuts one off. Idempotent: a second call answers { disconnected: 0 }. */
  disconnectAssistant(
    accessToken: string,
    clientId: string,
  ): Promise<{ disconnected: number } | Refused>;
  /** Emails the referral link to each address the platform hasn't already invited. */
  invite(
    userId: string,
    emails: string[],
    fromName?: string,
  ): Promise<InviteResult>;
  /**
   * Plan and spend checks before work Takeaway pays its own provider for. With `quantity` (v0.18,
   * at most 4 hours of audio) the piece is held against the allowance until a usage message
   * carries `hold` back (a zero report for a piece that failed), or for 60 minutes. With
   * `provider` and `model` (v0.19) the most it can cost is held on the spend ceilings too, until
   * that report swaps it for the real cost. A refusal is an answer, never a throw.
   */
  admitWork(
    accessToken: string,
    work: Work & {
      limit: string;
      quantity?: number;
      provider?: string;
      model?: string;
      /**
       * v0.24: up to 120 of `A-Za-z0-9_.:-`. The same key always returns the same hold,
       * `hold_k_<key>`, held, reported or expired, so a retry is never held or charged again.
       */
      key?: string;
      /**
       * v0.26: a free re-run of a piece Platform already billed under `key`. It runs every check but
       * the allowance, holds and charges nothing, and answers `covered: true`; a key never billed
       * is refused `not_covered`. Send no usage for it.
       */
      rerun?: boolean;
      /**
       * A new try (`key`) of the recording an earlier key already admitted: held afresh, but let
       * in as a retry of that key, needing a signed-in, unpaused person and no plan.
       */
      retryOf?: string;
    },
  ): Promise<
    | { ok: true; allowance: Allowance; hold?: string; covered?: boolean }
    | Refused
  >;
  /**
   * A model reply in Messages API format. Platform picks the model, holds the limits and writes
   * the ledger, so the app reports no usage for it. A refusal is an answer, never a throw.
   */
  generate(
    accessToken: string,
    work: Work & Generate,
  ): Promise<Generated | Refused>;
  /**
   * Something a person should look at (v0.19): logged, and emailed to the operator at most once
   * per kind per hour. Never a secret or a person's words.
   */
  alert(kind: string, detail?: Record<string, unknown>): Promise<void>;
}

/** Takeaway's model features. */
export type AiFeature =
  | "meeting_summary"
  | "note_title"
  | "note_chat"
  | "clean_copy";

/** The Messages API request, minus the model. Platform caps maxTokens per feature from its registry. */
export interface Generate {
  messages: unknown[];
  system?: unknown;
  maxTokens: number;
  tools?: unknown[];
  toolChoice?: unknown;
  stream?: boolean;
}

export interface Generated {
  ok: true;
  provider: string;
  model: string;
  /** With stream: true, Messages API server-sent events. Otherwise the Messages API response. */
  body: unknown | ReadableStream<Uint8Array>;
}

export interface Work {
  /** Takeaway's: "recorded_transcript", or an AiFeature for generate. It goes on the ledger entry. */
  feature: string;
  /** True when a person is looking at the screen for this result. */
  waiting: boolean;
  /** The meeting id. */
  ref?: string;
}

export interface Refused {
  ok: false;
  /**
   * `paused`: hosted work is stopped for this person until the next UTC day.
   * `app_paused`: it is stopped for everyone in the app until then. Not their doing.
   * `trial_paused`: today's pool for every trial is spent until then. Paid plans are untouched.
   * `busy`: two of this person's pieces are already held; try again when one finishes.
   * `rate_limited`: too many requests from this person for now (v0.25).
   * `no_route`: no model route serves this feature now (v0.25).
   * `unavailable`: Platform's own outage, the only refusal a deployment's own key may cover.
   */
  reason:
    | "signed_out"
    | "no_plan"
    | "limit"
    | "daily_limit"
    | "paused"
    | "app_paused"
    | "trial_paused"
    | "unavailable"
    | "busy"
    | "rate_limited"
    | "no_route"
    | "not_covered";
  allowance?: Allowance;
  /** With `limit` and `daily_limit`, the limit that ran out. */
  ranOut?: string;
  /** With `limit` and `daily_limit`, when it fills again. */
  resetsAt?: string;
  /** With `no_plan`, `limit` and `daily_limit`, the plan page, absent when no plan gives more. */
  checkoutUrl?: string;
}

export interface ConnectedAssistant {
  clientId: string;
  name: string;
  approvedAt: string;
  lastUsedAt: string | null;
}

export interface Referral {
  link: string;
  joined: number;
  paying: number;
  /** Signed up through the link, not paying yet. */
  pending: number;
  monthsEarned: number;
  monthsCap: number;
}

export interface InviteResult {
  sent: number;
  skipped: {
    email: string;
    reason: "invalid" | "limit" | "skipped";
  }[];
}

/** What goes on the platform-ledger-takeaway queue. */
export type LedgerMessage =
  | {
      v: 1;
      kind: "usage";
      id: string;
      app: "takeaway";
      userId: string;
      metric:
        | "transcribe_live_seconds"
        | "transcribe_batch_seconds"
        | "ai_tokens";
      quantity: number;
      at: string;
      ref?: string;
      /** Paid work: what it was for, what produced it, and what the provider billed. */
      feature?: string;
      provider?: string;
      model?: string;
      units?: Partial<
        Record<
          "audio_seconds" | "input_tokens" | "output_tokens" | "cached_tokens",
          number
        >
      >;
      /** The hold admitWork returned for this work. Reporting it ends the hold. */
      hold?: string;
    }
  | {
      v: 1;
      kind: "event" | "outcome";
      id: string;
      app: "takeaway";
      userId: string;
      type: string;
      at: string;
      subject?: { type: string; id: string };
      data?: Record<string, unknown>;
    };
