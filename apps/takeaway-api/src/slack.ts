// "Add to Slack": the person picks a channel on Slack's own page, and the app gets that channel's
// webhook link once. The link is the only thing kept, for five minutes at most, in the person's own
// Durable Object; Slack's access token is dropped, never revoked (revoking removes the webhook).
// Notes never pass through here. Never logged: the link, code, state, ticket, secret or channel.
import { readBodyText, unboundedBody } from "./metering";
import { b64url } from "./platform";

export const SLACK_CALLBACK_PATH = "/slack/callback";
/** How long a connect may take, and the most the link is ever kept. */
export const SLACK_TTL_MS = 5 * 60_000;
const MAX_BODY_BYTES = 1024;
const MAX_PARAM = 512;
const EXCHANGE_MS = 10_000;

/** One connect under way. `url` and `ticket` are there once Slack has answered. */
export interface SlackPending {
  nonce: string;
  claimHash: string;
  port: number;
  until: number;
  used?: boolean;
  url?: string;
  channel?: string;
  ticket?: string;
}

export const slackRandom = () =>
  b64url(crypto.getRandomValues(new Uint8Array(32)));

export async function sha256Hex(text: string) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(text),
  );
  return [...new Uint8Array(digest)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

const refuse = (status: number, error: string) =>
  Response.json({ error }, { status });

async function body(req: Request): Promise<Record<string, unknown> | Response> {
  const refused = unboundedBody(req, MAX_BODY_BYTES);
  if (refused) return refused;
  const text = await readBodyText(req, MAX_BODY_BYTES);
  if (text instanceof Response) return text;
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed && typeof parsed === "object")
      return parsed as Record<string, unknown>;
  } catch {}
  return {};
}

const owner = (env: Env, sub: string) => env.USERS.get(env.USERS.idFromName(sub));

export async function slackConnect(req: Request, env: Env, sub: string) {
  if (!env.SLACK_CLIENT_ID || !env.SLACK_CLIENT_SECRET)
    return refuse(503, "unavailable");
  const input = await body(req);
  if (input instanceof Response) return input;
  const { claim_hash: claimHash, port } = input;
  if (
    typeof claimHash !== "string" ||
    !/^[0-9a-f]{64}$/.test(claimHash) ||
    typeof port !== "number" ||
    !Number.isInteger(port) ||
    port < 1024 ||
    port > 65535
  )
    return refuse(400, "bad_request");
  const nonce = slackRandom();
  if (!(await owner(env, sub).slackStart(nonce, claimHash, port)))
    return refuse(400, "bad_request");
  const url = new URL("https://slack.com/oauth/v2/authorize");
  url.searchParams.set("client_id", env.SLACK_CLIENT_ID);
  url.searchParams.set("scope", "incoming-webhook");
  url.searchParams.set(
    "redirect_uri",
    new URL(req.url).origin + SLACK_CALLBACK_PATH,
  );
  url.searchParams.set("state", `${env.USERS.idFromName(sub)}.${nonce}`);
  return Response.json({ url: url.href, expires_in: SLACK_TTL_MS / 1000 });
}

export async function slackClaim(req: Request, env: Env, sub: string) {
  const input = await body(req);
  if (input instanceof Response) return input;
  const { secret, ticket } = input;
  if (typeof secret !== "string" || typeof ticket !== "string")
    return refuse(400, "bad_request");
  const claimed = await owner(env, sub).slackClaim(
    await sha256Hex(secret),
    ticket,
  );
  return claimed ? Response.json(claimed) : refuse(404, "not_found");
}

/** Only Slack's own webhook host over https, whatever the exchange answered. */
export function slackWebhook(value: unknown): string | undefined {
  if (typeof value !== "string" || !URL.canParse(value)) return undefined;
  const url = new URL(value);
  return url.protocol === "https:" &&
    url.hostname === "hooks.slack.com" &&
    !url.port &&
    !url.username &&
    !url.password &&
    url.pathname.startsWith("/services/")
    ? url.href
    : undefined;
}

const PRIVATE = {
  "Cache-Control": "no-store",
  "Referrer-Policy": "no-referrer",
};

const page = (status: number) =>
  new Response(
    "Slack wasn't connected. Go back to Takeaway and try again.",
    {
      status,
      headers: { ...PRIVATE, "Content-Type": "text/plain; charset=utf-8" },
    },
  );

const back = (port: number, query: string) =>
  new Response(null, {
    status: 302,
    headers: {
      ...PRIVATE,
      Location: `http://127.0.0.1:${port}/slack?${query}`,
    },
  });

/** Slack's redirect. No sign-in: the state is the proof, good once. */
export async function slackCallback(req: Request, env: Env) {
  const { origin, searchParams } = new URL(req.url);
  const state = searchParams.get("state") ?? "";
  const code = searchParams.get("code") ?? "";
  if (state.length > MAX_PARAM || code.length > MAX_PARAM) return page(400);
  const [id, nonce] = state.split(".");
  if (!id || !nonce) return page(400);
  let stub;
  try {
    stub = env.USERS.get(env.USERS.idFromString(id));
  } catch {
    return page(400); // not an id of ours
  }
  const port = await stub.slackTake(nonce);
  if (!port) return page(400);
  const cancelled = searchParams.has("error");
  if (cancelled || !code) {
    await stub.slackDrop(nonce);
    return cancelled ? back(port, "error=cancelled") : page(400);
  }
  let answer: {
    ok?: boolean;
    incoming_webhook?: { url?: unknown; channel?: unknown };
  };
  try {
    const res = await fetch("https://slack.com/api/oauth.v2.access", {
      method: "POST",
      redirect: "manual",
      body: new URLSearchParams({
        client_id: env.SLACK_CLIENT_ID ?? "",
        client_secret: env.SLACK_CLIENT_SECRET ?? "",
        code,
        redirect_uri: origin + SLACK_CALLBACK_PATH,
      }),
      signal: AbortSignal.timeout(EXCHANGE_MS),
    });
    answer = await res.json();
  } catch (error) {
    console.error("slack exchange failed", (error as Error).name);
    await stub.slackDrop(nonce);
    return page(502);
  }
  const url = answer.ok
    ? slackWebhook(answer.incoming_webhook?.url)
    : undefined;
  if (!url) {
    await stub.slackDrop(nonce);
    return page(answer.ok ? 400 : 502);
  }
  const ticket = slackRandom();
  const channel = String(answer.incoming_webhook?.channel ?? "").slice(0, 100);
  return (await stub.slackStore(nonce, url, channel, ticket))
    ? back(port, `ticket=${ticket}`)
    : page(400);
}
