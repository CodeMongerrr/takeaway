import { alert } from "./metering";

/**
 * Errors tell us, as Platform's Workers do: a crash, an answer 5xx we didn't plan (a 502 says a
 * provider failed and a 503 an outage, both planned and said to the person), a failed cron, and
 * work kept alive with waitUntil that failed. An alert names the route with ids taken out and the
 * error's type: never a body, query, header, token or anyone's id.
 */

/** A path with its ids taken out, so alerts group by route and carry no one's id. */
export const routeOf = (url: string) =>
  new URL(url).pathname
    .split("/")
    .map((part) =>
      /^(usr|team|sub|cus|pay|grant|hold|sid|chunk|job|file|mtg)_|^[0-9a-f-]{16,}$|^\d{3,}$/i.test(
        part,
      )
        ? ":id"
        : part,
    )
    .join("/")
    .slice(0, 80);

const errorOf = (error: unknown) =>
  (error instanceof Error ? error.name || "Error" : typeof error).slice(0, 40);

/** Never throws and never holds up an answer. */
const tell = (
  env: Env,
  ctx: ExecutionContext | undefined,
  detail: Record<string, unknown>,
) => {
  try {
    const sent = alert(env, "worker_error", detail).catch(() => {});
    ctx?.waitUntil(sent);
  } catch {
    // An alert that can't start changes nothing for the request.
  }
};

export function alertOnErrors(
  handler: ExportedHandler<Env> & { fetch: ExportedHandlerFetchHandler<Env> },
): ExportedHandler<Env> & { fetch: ExportedHandlerFetchHandler<Env> } {
  return {
    ...handler,
    async fetch(req, env, ctx) {
      const where = `${req.method} ${routeOf(req.url)}`;
      // Work the request leaves running: a failure there tells us too.
      const watched: ExecutionContext = Object.assign(Object.create(ctx), {
        waitUntil: (work: Promise<unknown>) =>
          ctx.waitUntil(
            Promise.resolve(work).catch((error) =>
              tell(env, ctx, {
                where,
                step: "waitUntil",
                error: errorOf(error),
              }),
            ),
          ),
        passThroughOnException: () => ctx.passThroughOnException(),
      });
      try {
        const res = await handler.fetch(req, env, watched);
        if (res.status >= 500 && res.status !== 502 && res.status !== 503)
          tell(env, ctx, { where, status: res.status });
        return res;
      } catch (error) {
        tell(env, ctx, { where, error: errorOf(error) });
        throw error;
      }
    },
    ...(handler.scheduled && {
      async scheduled(controller, env, ctx) {
        try {
          await handler.scheduled!(controller, env, ctx);
        } catch (error) {
          tell(env, ctx, {
            where: `cron ${controller.cron}`,
            error: errorOf(error),
          });
          throw error;
        }
      },
    }),
  };
}
