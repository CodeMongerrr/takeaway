import { env, exports } from "cloudflare:workers";
import { runDurableObjectAlarm, runInDurableObject } from "cloudflare:test";
import { afterEach, expect, it, vi } from "vitest";

import config from "../wrangler.jsonc?raw";
import { sha256Hex, slackClaim, slackConnect, slackWebhook } from "../src/slack";
import { user } from "../src/user-state";

const ORIGIN = "https://takeaway.example.com";
const LINK = "https://hooks.slack.com/services/T0/B0/xyz";
const app = () =>
  ({ ...env, SLACK_CLIENT_ID: "cid", SLACK_CLIENT_SECRET: "shh" }) as Env;
const post = (path: string, body: unknown) => {
  const text = JSON.stringify(body);
  return new Request(ORIGIN + path, {
    method: "POST",
    headers: { "content-length": String(text.length) },
    body: text,
  });
};

afterEach(() => vi.restoreAllMocks());

async function connect(sub: string, secret: string) {
  const res = await slackConnect(
    post("/slack/connect", {
      claim_hash: await sha256Hex(secret),
      port: 4321,
    }),
    app(),
    sub,
  );
  const { url } = await res.json<{ url: string }>();
  return new URL(url).searchParams.get("state")!;
}

const callback = (query: string) =>
  exports.default.fetch(
    new Request(`${ORIGIN}/slack/callback?${query}`, { redirect: "manual" }),
  );

const claim = (sub: string, secret: string, ticket: string) =>
  slackClaim(post("/slack/claim", { secret, ticket }), app(), sub);

it("hands the channel's link once, to the account, secret and computer that asked", async () => {
  vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
    Response.json({
      ok: true,
      access_token: "xoxb-dropped",
      incoming_webhook: { url: LINK, channel: "#notes" },
    }),
  );
  const state = await connect("usr_slack", "secret-1");
  const res = await callback(`code=c&state=${state}`);
  expect(res.status).toBe(302);
  const to = new URL(res.headers.get("location")!);
  expect(to.origin).toBe("http://127.0.0.1:4321");
  const ticket = to.searchParams.get("ticket")!;
  // The state is good once.
  expect((await callback(`code=c&state=${state}`)).status).toBe(400);
  expect((await claim("usr_other", "secret-1", ticket)).status).toBe(404);
  expect((await claim("usr_slack", "secret-2", ticket)).status).toBe(404);
  expect((await claim("usr_slack", "secret-1", "no")).status).toBe(404);
  const claimed = await claim("usr_slack", "secret-1", ticket);
  expect(await claimed.json()).toEqual({ url: LINK, channel: "#notes" });
  expect((await claim("usr_slack", "secret-1", ticket)).status).toBe(404);
});

it("keeps nothing after a cancel, a bad state or five minutes", async () => {
  const state = await connect("usr_slack_no", "s");
  const res = await callback(`error=access_denied&state=${state}`);
  expect(res.headers.get("location")).toBe(
    "http://127.0.0.1:4321/slack?error=cancelled",
  );
  expect((await callback("code=c&state=nope.x")).status).toBe(400);
  await connect("usr_slack_late", "s");
  const me = user(env, "usr_slack_late");
  const later = Date.now() + 5 * 60_000 + 1;
  vi.spyOn(Date, "now").mockReturnValue(later);
  await runDurableObjectAlarm(me);
  await runInDurableObject(me, async (_, state) =>
    expect(await state.storage.get("slack")).toBeUndefined(),
  );
});

it("never lets a later alarm hold back an earlier one", async () => {
  const me = user(env, "usr_slack_alarm");
  await me.setRevocation({ at: 0 } as never);
  await me.slackStart("n", "h", 4321);
  await runInDurableObject(me, async (_, state) =>
    expect(await state.storage.getAlarm()).toBeLessThanOrEqual(
      Date.now() + 5 * 60_000,
    ),
  );
  await me.setRevocation({ at: 1 } as never);
  await runInDurableObject(me, async (_, state) =>
    expect(await state.storage.getAlarm()).toBeLessThanOrEqual(
      Date.now() + 5 * 60_000,
    ),
  );
});

it("takes only Slack's webhook host, and keeps query strings out of the logs", () => {
  expect(slackWebhook(LINK)).toBe(LINK);
  for (const bad of [
    "http://hooks.slack.com/services/a",
    "https://hooks.slack.com.evil.test/services/a",
    "https://u@hooks.slack.com/services/a",
    "https://hooks.slack.com:8443/services/a",
    "https://hooks.slack.com/triggers/a",
  ])
    expect(slackWebhook(bad), bad).toBeUndefined();
  expect(config).toContain('"redact_query_string": true');
});
