// How a fixture is compared with a Worker's real answer: values that change every run become placeholders.
// Each service's contract test imports this, and so can an app's own test of the same fixtures.
const ISO = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?Z$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

/** `swap` names exact values to replace, such as a generated client id: { [value]: '<client_id>' }. */
export function normalise(v: unknown, swap: Record<string, string> = {}): unknown {
  if (typeof v === 'string') return swap[v] ?? (ISO.test(v) ? '<iso>' : UUID.test(v) ? '<uuid>' : v);
  if (Array.isArray(v)) return v.map((x) => normalise(x, swap));
  if (v && typeof v === 'object') return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, normalise(x, swap)]));
  return v;
}

export interface FixtureFile { contract: string; call: string; how: string; cases: { name: string; says: string; request: unknown; response: unknown }[] }
