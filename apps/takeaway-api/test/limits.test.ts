import { expect, it } from "vitest";

// @ts-expect-error plain script, no types
import { withLimits } from "../scripts/limits.mjs";

it("takes the deploy's limits from the tracked example and keeps the rest", () => {
  const stored =
    '{ "vars": { "A": "1" }, "ratelimits": [ { "limit": 10 } ], "x": 2 }';
  const example = '{ "ratelimits": [ { "limit": 60 } ] }';
  expect(withLimits(stored, example)).toBe(
    '{ "vars": { "A": "1" }, "ratelimits": [ { "limit": 60 } ], "x": 2 }',
  );
  expect(() => withLimits("{}", example)).toThrow();
});
