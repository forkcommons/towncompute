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

Staff screens: Activity, People, Guest invites, Monthly allowance, Backup AI
providers, Your machines, System status, Problem reports, Security, Staff,
Staff activity, Records and Settings. Sign out is in the header; a 401 on any
request returns to the sign-in screen.

## Checks

```sh
pnpm typecheck
pnpm lint
pnpm test
```

## End-to-end (local only, needs the service and `towncompute_dev`)

Create the test staff user once (password in the repo-root `.env` as
`TC_E2E_STAFF_PASSWORD`):

```sh
TOWNCOMPUTE_NEW_STAFF_PASSWORD=... cargo run --manifest-path ../service/Cargo.toml -- \
  create-staff --email e2e-staff@example.test --name "E2E Staff"
```

With the service and `pnpm dev` running:

```sh
pnpm exec playwright install chromium
pnpm exec playwright test e2e/screenshots.spec.ts
```

Screenshots are written to `C:\dev\phase-logs\s9\screens`.
