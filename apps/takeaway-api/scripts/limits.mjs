// The deploy's wrangler config is a stored secret. Its rate limits are replaced with the tracked
// example's, so a limit changed in the repo can't be left behind by an old secret.
const BLOCK = /"ratelimits"\s*:\s*\[[^\]]*\]/;

export function withLimits(config, example) {
  const limits = example.match(BLOCK)?.[0];
  if (!limits || !BLOCK.test(config))
    throw new Error("no ratelimits block to take limits from or to");
  return config.replace(BLOCK, () => limits);
}

if (globalThis.process?.argv[1]?.endsWith("limits.mjs")) {
  const { readFileSync, writeFileSync } = await import("node:fs");
  const [config, example] = process.argv.slice(2);
  writeFileSync(
    config,
    withLimits(readFileSync(config, "utf8"), readFileSync(example, "utf8")),
  );
}
