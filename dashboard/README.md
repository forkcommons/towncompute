# TownCompute dashboard

React/TypeScript staff dashboard. It talks to the service over HTTP only.

## Development

Start the service on `127.0.0.1:8090` against `towncompute_dev`, then:

```sh
pnpm install
pnpm dev
```

Open http://127.0.0.1:5173. The Vite dev server proxies `/auth`, `/admin`,
`/setup`, `/me`, `/v1`, `/feedback` and `/guest/redeem` to the service, so the
session cookie stays same-origin.

Staff screens: Activity, People, Guest invites, Problem reports, Sign-in
security, Monthly allowance, Your computers, Backup AI services, System status,
Staff, Staff activity and Settings (with the records log). Sign out is in the header; a 401 on any
request returns to the sign-in screen.

## Checks

```sh
pnpm typecheck
pnpm lint
pnpm test
```

## End-to-end (local only)

The suite starts its own service on port 8095, a stand-in for LUCID and the
built dashboard. It needs a `towncompute_test` database: set `TEST_DATABASE_URL`
in the repo-root `.env`. Then:

```sh
pnpm build
pnpm exec playwright install chromium
pnpm test:e2e
```

Screenshots go under the folder named in `TC_E2E_SCREENSHOT_DIR`; without it,
`e2e/screens.ts` picks a folder.
