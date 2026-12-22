# The hosted API

A Cloudflare Worker in TypeScript. It checks sign-in tokens, relays recordings and summary requests, meters usage, and serves nothing else. Read `README.md` for setup.

## Key places

- `src/index.ts`: the route table, each route's scope and its handler.
- `src/platform.ts`: the contract with the account service. A change here needs that service to agree.
- `src/soniox.ts`: transcription and the cleanup of what Soniox keeps.
- `src/llm.ts`: the summary and chat relay.
- `src/metering.ts`: alerts and ledger messages.
- `src/recordings.ts`: the upload and job endpoints.
- `test/*.test.ts`: the vitest tests.

## Traps

- Never log a token, audio, a transcript or meeting text.
- Secrets come from Worker secrets or a local env file, never the repository.
- A new endpoint needs a route entry and a scope in `src/index.ts`.
- Request URLs are logged without their query string.
- `api.test.ts` is long; add a test next to the feature's own describe block.

## How to test

- `pnpm run typecheck`
- `pnpm test`
- One file: `pnpm test -- <file>`
