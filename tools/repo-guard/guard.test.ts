// Tests for the repo guard: account values from *.local.json(c) less what the committed
// *.example.jsonc holds, allow markers, and the refusal when no local files exist.
// Run: node --test tools/repo-guard/guard.test.ts
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { accountValues } from './account-values.ts';

const HERE = fileURLToPath(new URL('.', import.meta.url));

/** A fresh git repo holding a copy of the guard, with these files committed. */
function repo(files: Record<string, string>, ignored: Record<string, string> = {}): string {
  const dir = mkdtempSync(join(tmpdir(), 'guard-'));
  const git = (...args: string[]) => execFileSync('git', args, { cwd: dir, stdio: 'ignore' });
  git('init', '-q');
  git('config', 'user.email', 'tester@users.noreply.github.com');
  git('config', 'user.name', 'Tester');
  mkdirSync(join(dir, 'tools'), { recursive: true });
  cpSync(HERE, join(dir, 'tools/repo-guard'), { recursive: true });
  writeFileSync(join(dir, '.gitignore'), '*.local.json\n*.local.jsonc\n');
  for (const [path, text] of Object.entries({ ...files, ...ignored })) {
    mkdirSync(join(dir, path, '..'), { recursive: true });
    writeFileSync(join(dir, path), text);
  }
  git('add', '-A');
  git('commit', '-qm', 'fixture');
  return dir;
}

const guard = (dir: string, ...flags: string[]) =>
  spawnSync('node', ['tools/repo-guard/check-clean.ts', ...flags], { cwd: dir, encoding: 'utf8' });

// Built from parts so this file never holds a long hex run itself.
const VARIED_HEX = ['9f3a7c1e5b2d', '4a8f6c0e1d3b', '7a5c9e2f4b6d', '8c0a1e3f5d7b'].join('');

test('account values skip what the example holds, public keys and JSONC comments', () => {
  const dir = mkdtempSync(join(tmpdir(), 'values-'));
  const local = join(dir, 'wrangler.local.jsonc');
  writeFileSync(
    local,
    `{
      // the account
      "account_id": "acct-real-123456",
      "vars": { "AUDIENCE": "public-audience", "NAME": "shared-name" },
    }`,
  );
  writeFileSync(join(dir, 'wrangler.example.jsonc'), '{ "vars": { "NAME": "shared-name" } }');
  assert.deepEqual(accountValues(local), ['acct-real-123456']);
});

test('a checkout without local files refuses unless told to skip account values', () => {
  const dir = repo({ 'README.md': 'hello\n' });
  const refused = guard(dir);
  assert.equal(refused.status, 2);
  assert.match(refused.stdout, /CANNOT CHECK/);
  assert.equal(guard(dir, '--no-local-values').status, 0);
});

test('a long varied hex string fails, and passes only inside allow markers', () => {
  const bare = repo({ 'src/key.txt': `token ${VARIED_HEX}\n` });
  assert.equal(guard(bare, '--no-local-values').status, 1);
  const marked = repo({
    'src/key.txt': `// check-clean:allow-start public test key\ntoken ${VARIED_HEX}\n// check-clean:allow-end\n`,
  });
  assert.equal(guard(marked, '--no-local-values').status, 0);
});

test('an account value from a local file is caught in a committed file', () => {
  const dir = repo(
    { 'src/config.txt': 'uses acct-real-123456 here\n' },
    { 'wrangler.local.json': '{ "account_id": "acct-real-123456" }' },
  );
  const result = guard(dir);
  assert.equal(result.status, 1);
  assert.match(result.stdout, /src\/config\.txt/);
});
