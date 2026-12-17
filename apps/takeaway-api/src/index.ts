// Takeaway's Worker. The shapes it shares with the account service are in src/platform.ts.
// It checks tokens itself, keeps sign-outs and the plan in each user's Durable Object, sends
// finished recordings to Soniox, sends model requests through the platform's generate, and puts
// usage and events on the platform's ledger queue.
// Logs carry failures only: never audio, transcripts, custom words or anything a person said.
import { WorkerEntrypoint } from "cloudflare:workers";

import { llmRoute } from "./llm";
import { platform, signIn, tooMany, unboundedBody } from "./metering";
import {
  type AccessClaims,
  type Jwks,
  type PlanChange,
  type PlatformHooks as Hooks,
  type Revocation,
  revokedInKv,
  TokenError,
  verifyAccessToken,
  type Refused,
} from "./platform";
import { recordRoute, viewPiece } from "./recordings";
import { sonioxCallback, sweepSoniox } from "./soniox";
import { user } from "./user-state";

const MAX_INVITES_BODY_BYTES = 16 * 1024;
/** {"clientId": "..."} with an id of at most 200 characters. */
const MAX_DISCONNECT_BODY_BYTES = 1024;
/** {"device": "<64 hex>"}, with room to spare. */
const MAX_TRIAL_BODY_BYTES = 1024;
/** How often an unknown signing key may send us to the issuer for its keys. */
const JWKS_REFETCH_MS = 60_000;

/** Only the platform binds to this. It has no public route. */
export class PlatformHooks extends WorkerEntrypoint<Env> implements Hooks {
  async revoke(userId: string, r: Revocation) {
    await user(this.env, userId).setRevocation(r);
  }

  async deleteUser(userId: string) {
    await user(this.env, userId).forget();
    return { done: true as const };
  }

  /** Billing changed the plan: the next request reads the new one, not the cached one (v0.25). */
  async planChanged(userId: string, _plan: PlanChange) {
    await user(this.env, userId).forgetAllowance();
  }

  /** Notes live on the person's devices, so there is nothing here to export. */
  async exportUser(_userId: string) {
    return new ReadableStream<Uint8Array>({ start: (c) => c.close() });
  }
}

/** Each route and the scope it needs. */
const ROUTES: Record<string, string> = {
  // A finished recording, transcribed after the meeting.
  "POST /listen": "takeaway:record",
  // The path the Takeaway apps use for hosted speech.
  "POST /stt/listen": "takeaway:record",
  // The same, as a background job the app polls, so a dropped connection or a sleep loses nothing.
  "POST /stt/jobs": "takeaway:record",
  "GET /stt/jobs/:id": "takeaway:record",
  "GET /allowance": "takeaway:read",
  "GET /me": "takeaway:read",
  "POST /trial": "takeaway:write",
  "POST /signout-everywhere": "takeaway:write",
  "DELETE /account": "takeaway:write",
  // Referral link, counts and invite emails.
  "GET /referrals": "takeaway:read",
  // The AI assistants the person connected, and cutting one off (Platform v0.27, section 20).
  "GET /assistants": "takeaway:read",
  "POST /assistants/disconnect": "takeaway:write",
  "POST /invites": "takeaway:write",
  // Hosted summaries and chat. The apps send a Messages API body; Platform's generate answers it.
  "POST /llm/messages": "takeaway:write",
};

/**
 * The connector's door into Takeaway, reached only over the platform's service binding, which has
 * already checked the token. Meetings live on the person's own devices, so there is nothing hosted
 * to offer an AI tool. It speaks enough MCP to say so.
 */
export class McpHandler extends WorkerEntrypoint<Env> {
  async fetch(req: Request): Promise<Response> {
    if (req.method !== "POST")
      return new Response(null, { status: 405, headers: { Allow: "POST" } });
    const call = await req
      .json<{
        id?: unknown;
        method?: string;
        params?: { protocolVersion?: string };
      }>()
      .catch(() => null);
    const reply = (body: object) =>
      Response.json({ jsonrpc: "2.0", id: call?.id ?? null, ...body });
    if (!call || typeof call.method !== "string")
      return reply({ error: { code: -32600, message: "Invalid request" } });
    if (call.id === undefined) return new Response(null, { status: 202 }); // a notification
    switch (call.method) {
      case "initialize":
        return reply({
          result: {
            protocolVersion: call.params?.protocolVersion ?? "2025-06-18",
            capabilities: { tools: {} },
            serverInfo: { name: "takeaway", version: "0.1.0" },
          },
        });
      case "ping":
        return reply({ result: {} });
      case "tools/list":
        return reply({ result: { tools: [] } });
      default:
        return reply({ error: { code: -32601, message: "Method not found" } });
    }
  }
}

/** One request invites at most this many people; the platform also limits per day. */
export const MAX_INVITES = 20;

/** The trimmed, lower-cased, de-duplicated emails of an invite body, or null when it isn't one. */
export function inviteEmails(body: unknown): string[] | null {
  const list = (body as { emails?: unknown } | null)?.emails;
  if (!Array.isArray(list) || list.length === 0 || list.length > MAX_INVITES)
    return null;
  if (!list.every((email) => typeof email === "string")) return null;
  const emails = [
    ...new Set(list.map((email: string) => email.trim().toLowerCase())),
  ];
  return emails.every((email) => /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email))
    ? emails
    : null;
}

/**
 * Platform's answer about connected assistants, as is; a refusal or a failure is an error the app
 * can tell apart, never an empty list that would read as "nothing connected".
 */
async function assistantsAnswer(
  ask: () => Promise<unknown>,
): Promise<Response> {
  let answer: unknown;
  try {
    answer = await ask();
  } catch {
    // Who or which assistant isn't logged: only that Platform failed.
    console.error("assistants call failed");
    return Response.json(
      { error: "unavailable" },
      { status: 503, headers: { "Retry-After": "60" } },
    );
  }
  const refused = answer as (Partial<Refused> & { refused?: boolean }) | null;
  // An assistant's own token is answered { refused: true } (v0.27 §20): only the person may ask.
  if (refused && typeof refused === "object" && refused.refused === true)
    return Response.json({ error: "refused" }, { status: 403 });
  if (refused && typeof refused === "object" && refused.ok === false)
    return refused.reason === "signed_out"
      ? signIn()
      : Response.json(
          { error: refused.reason ?? "unavailable" },
          { status: 503 },
        );
  return Response.json(answer);
}

/** Keys fetched from the issuer after a rotation, added to the configured ones. */
let fetchedKeys: { keys: Jwks["keys"]; at: number; failedAt: number } = {
  keys: [],
  at: 0,
  failedAt: 0,
};
/** The issuer fetch under way, which every request with an unknown key waits on. */
let fetching: Promise<void> | undefined;
/** After a failed fetch, how long before another may try: short, so a blip signs no one out. */
const JWKS_RETRY_MS = 5_000;

/**
 * Checks a token against the configured keys and any fetched since. A key id neither knows waits
 * for one shared fetch of the issuer's JWKS (at most once a minute once it worked), so a rotation
 * doesn't sign anyone out.
 */
async function verify(token: string, env: Env): Promise<AccessClaims> {
  const check = () =>
    verifyAccessToken(token, {
      jwks: {
        keys: [...JSON.parse(env.PLATFORM_JWKS).keys, ...fetchedKeys.keys],
      },
      issuer: env.PLATFORM_ISSUER,
      audience: env.AUDIENCE,
    });
  try {
    return await check();
  } catch (e) {
    if (!(e instanceof TokenError && e.message === "unknown key")) throw e;
  }
  fetching ??= fetchKeys(env).finally(() => (fetching = undefined));
  await fetching;
  return check();
}

async function fetchKeys(env: Env) {
  const now = Date.now();
  if (
    now - fetchedKeys.at < JWKS_REFETCH_MS ||
    now - fetchedKeys.failedAt < JWKS_RETRY_MS
  )
    return;
  const res = await fetch(
    new URL("/.well-known/jwks.json", env.PLATFORM_ISSUER),
  ).catch(() => null);
  const { keys } = res?.ok
    ? await res.json<Partial<Jwks>>().catch(() => ({}) as Partial<Jwks>)
    : {};
  fetchedKeys = Array.isArray(keys)
    ? { keys, at: now, failedAt: 0 }
    : { ...fetchedKeys, failedAt: now };
}

/**
 * Takeaway's own sign-in clients, as the account service's contract lists them. Outside AI tools
 * can be granted this audience too, but they reach Takeaway through the connector instead.
 */
const CLIENTS = new Set([
  "takeaway-desktop",
  "takeaway-desktop-dev",
  "takeaway-desktop-staging",
  "takeaway-desktop-nightly",
  "takeaway-mobile",
  "takeaway-mobile-dev",
  "takeaway-mobile-staging",
  "takeaway-web",
]);

export default {
  async fetch(req, env, ctx): Promise<Response> {
    const path = new URL(req.url).pathname;
    // Soniox's callback carries its own secret, not a person's token.
    if (req.method === "POST" && path === "/soniox/webhook")
      return sonioxCallback(req, env, ctx);
    let claims: AccessClaims;
    let token: string;
    try {
      token =
        req.headers.get("Authorization")?.match(/^Bearer (.+)$/)?.[1] ?? "";
      claims = await verify(token, env);
    } catch {
      return signIn();
    }
    if (!CLIENTS.has(claims.client_id))
      return new Response("only the Takeaway apps can use this API", {
        status: 403,
      });
    const jobId = path.match(/^\/stt\/jobs\/(chunk_[\w.:-]{1,120})$/)?.[1];
    const route = `${req.method} ${jobId ? "/stt/jobs/:id" : path}`;
    const scope = ROUTES[route];
    if (!scope) return new Response("Not found", { status: 404 });
    if (!claims.scope.split(" ").includes(scope)) {
      return new Response(`needs ${scope}`, {
        status: 403,
        headers: {
          "WWW-Authenticate": `Bearer error="insufficient_scope", scope="${scope}"`,
        },
      });
    }
    const limiter =
      route === "POST /llm/messages"
        ? env.LLM_LIMITER
        : route === "POST /listen" ||
            route === "POST /stt/listen" ||
            route === "POST /stt/jobs"
          ? env.STT_LIMITER
          : route === "GET /stt/jobs/:id"
            ? env.POLL_LIMITER
            : undefined;
    if (limiter && !(await limiter.limit({ key: claims.sub })).success)
      return tooMany();
    const me = user(env, claims.sub);

    if (route === "GET /stt/jobs/:id") {
      if (await revokedInKv(env.PLATFORM_REVOCATIONS, claims)) return signIn();
      return viewPiece(env, claims.sub, jobId!);
    }
    if (
      route === "POST /listen" ||
      route === "POST /stt/listen" ||
      route === "POST /stt/jobs"
    )
      return recordRoute(
        req,
        env,
        ctx,
        claims,
        token,
        route === "POST /stt/jobs",
      );
    if (route === "POST /llm/messages")
      return llmRoute(req, env, ctx, claims, token);
    if (route === "GET /allowance") {
      // Live, since the app asks right after a purchase.
      const allowance = await me.allowanceFor(claims, true);
      return allowance ? Response.json(allowance) : signIn();
    }

    // The rest reads the KV copy, at most about a minute behind.
    if (await revokedInKv(env.PLATFORM_REVOCATIONS, claims)) return signIn();
    if (route === "GET /me")
      return Response.json(await platform(env).user(claims.sub));
    if (route === "GET /referrals")
      return Response.json(await platform(env).referral(claims.sub));
    if (route === "GET /assistants")
      return assistantsAnswer(() => platform(env).assistants(token));
    if (route === "POST /assistants/disconnect") {
      const refused = unboundedBody(req, MAX_DISCONNECT_BODY_BYTES);
      if (refused) return refused;
      const { clientId } =
        ((await req.json().catch(() => null)) as {
          clientId?: unknown;
        } | null) ?? {};
      if (typeof clientId !== "string" || !clientId || clientId.length > 200)
        return new Response("expected { clientId }", { status: 400 });
      return assistantsAnswer(() =>
        platform(env).disconnectAssistant(token, clientId),
      );
    }
    if (route === "POST /invites") {
      const refused = unboundedBody(req, MAX_INVITES_BODY_BYTES);
      if (refused) return refused;
      const emails = inviteEmails(await req.json().catch(() => null));
      if (!emails)
        return new Response(
          `expected { emails: [...] }, at most ${MAX_INVITES}`,
          {
            status: 400,
          },
        );
      // The email says who it's from; the platform has no names, so it gets the account's.
      const name = (await platform(env).user(claims.sub))?.name ?? undefined;
      return Response.json(
        await platform(env).invite(claims.sub, emails, name || undefined),
      );
    }
    if (route === "POST /signout-everywhere") {
      await platform(env).signOutEverywhere(token);
      return new Response(null, { status: 204 });
    }
    // A plan change or deletion is rare and sensitive, so ask the platform live.
    if (!(await platform(env).checkSession(claims)).ok) return signIn();
    if (route === "POST /trial") {
      // {"device": "<64 hex>"} at most, or no body at all from older apps.
      const refused = req.body && unboundedBody(req, MAX_TRIAL_BODY_BYTES);
      if (refused) return refused;
      const body = (await req.json().catch(() => ({}))) as {
        device?: unknown;
      } | null;
      // Already a hash; anything else is dropped, as Platform would.
      const device =
        typeof body?.device === "string" && /^[0-9a-f]{64}$/.test(body.device)
          ? body.device
          : undefined;
      const allowance = await me.startTrial(claims, device);
      return allowance ? Response.json(allowance) : signIn();
    }
    return Response.json(await platform(env).deleteAccount(token)); // DELETE /account, the token is the proof the user asked
  },

  async scheduled(_controller, env) {
    await sweepSoniox(env);
  },
} satisfies ExportedHandler<Env>;

// What tests and wrangler reach through the main module.
export { UserState } from "./user-state";
export {
  LONGEST_REQUEST_MS,
  MAX_UPLOAD_BYTES,
  ORPHAN_AGE_MS,
  sweepSoniox,
  toWords,
  transcribeWait,
} from "./soniox";
export { limitReached, refusedResponse, spent } from "./metering";
export { SCOPE, outputBudget, scoped } from "./llm";
