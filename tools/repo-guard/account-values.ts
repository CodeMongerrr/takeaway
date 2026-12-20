// Account values from this repo's ignored *.local.json(c) files, shared by check-clean.ts (push
// time) and local-rules.ts (commit time), so both look for the same values.
import { existsSync, readFileSync } from 'node:fs';

/** Shorter values match too much ordinary text to be worth flagging. */
export const MIN_ACCOUNT_VALUE = 6;

// The ignored local files are JSON or wrangler's JSONC (comments, trailing commas).
export const parseJsonc = (text: string): unknown => {
  let out = '';
  for (let i = 0; i < text.length; i++) {
    const quoted = text[i] === '"' ? /^"(?:[^"\\]|\\.)*"/.exec(text.slice(i)) : null;
    if (quoted) {
      out += quoted[0];
      i += quoted[0].length - 1;
    } else if (text.startsWith('//', i)) {
      const end = text.indexOf('\n', i);
      i = (end === -1 ? text.length : end) - 1;
    } else if (text.startsWith('/*', i)) {
      const end = text.indexOf('*/', i + 2);
      i = end === -1 ? text.length : end + 1;
    } else {
      out += text[i];
    }
  }
  return JSON.parse(out.replace(/,(\s*[}\]])/g, '$1'));
};

export const flatten = (v: unknown): string[] =>
  typeof v === 'string' ? [v] : v && typeof v === 'object' ? Object.values(v).flatMap(flatten) : [];

// A wrangler *.local.jsonc is a whole config. Only what its committed *.example.jsonc lacks is
// an account value, less the public token audience, model choice and endpoint.
const PUBLIC_KEYS = new Set(['AUDIENCE', 'LLM_MODEL', 'LLM_BASE_URL']);
const CRON = /^[\d*/,\- ]+$/;
export const accountValues = (path: string): string[] => {
  const walk = (v: unknown, key = ''): string[] =>
    typeof v === 'string' ? (PUBLIC_KEYS.has(key) ? [] : [v]) : v && typeof v === 'object' ? Object.entries(v).flatMap(([k, x]) => walk(x, k)) : [];
  const text = readFileSync(path, 'utf8');
  if (!path.endsWith('.jsonc')) return flatten(JSON.parse(text));
  const example = path.replace(/\.local\.jsonc$/, '.example.jsonc');
  const known = existsSync(example) ? readFileSync(example, 'utf8') : '';
  // A cron schedule ("0 * * * *") names no account, and matches inside any other schedule.
  return walk(parseJsonc(text)).filter((v) => !known.includes(JSON.stringify(v)) && !CRON.test(v));
};
