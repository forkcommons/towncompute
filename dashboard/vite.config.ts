import { readFileSync } from 'node:fs'

import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

import { lucidSourceUrl, parseLucidCommit } from './src/sourceLinks.ts'

// The exact LUCID source tree shipped in the installers, read from the pin the
// installers download. Failing the build is better than an AGPL link to the
// wrong commit.
const thirdPartyLock = readFileSync(
  new URL('../deploy/third-party.lock', import.meta.url),
  'utf8',
)
const lucidCommit = parseLucidCommit(thirdPartyLock)
if (!lucidCommit) {
  throw new Error('deploy/third-party.lock has no lucid_commit')
}
const lucidSource = lucidSourceUrl(lucidCommit)

// The dashboard talks to the service over HTTP only. In dev the Vite server
// proxies the cookie-authenticated service paths, keeping requests same-origin.
// E2E runs point this at their own service with TC_SERVICE_URL.
const service = process.env.TC_SERVICE_URL ?? 'http://127.0.0.1:8090'

// `changeOrigin: false` keeps the browser's Host header, so the service's
// same-origin check sees the dashboard's origin and accepts the cookie request.
const proxyTarget = { target: service, changeOrigin: false }

const proxy = {
  '/auth': proxyTarget,
  '/admin': proxyTarget,
  // `/setup` is both a dashboard page (GET) and the setup API (POST).
  '/setup': {
    ...proxyTarget,
    bypass: (req: { method?: string; url?: string }) =>
      req.method === 'GET' && /^\/setup\/?(\?|$)/.test(req.url ?? '')
        ? '/index.html'
        : undefined,
  },
  '/v1': proxyTarget,
  // The chat page's profile, balance and chat-history routes.
  '/me': proxyTarget,
  // "Report a problem" from the member chat page and staff sidebar.
  '/feedback': proxyTarget,
  // Only the redeem API call goes to the service. `/guest/<code>` is the
  // public page and is served by the SPA fallback like any other route.
  '/guest/redeem': proxyTarget,
}

export default defineConfig({
  plugins: [react()],
  // Both the member chat footer and the staff "Source code" links read this, so
  // the LUCID address lives in one place.
  define: {
    'import.meta.env.VITE_LUCID_SOURCE_URL': JSON.stringify(lucidSource),
  },
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy,
  },
  // `vite preview` serves the built dashboard; E2E uses it to avoid sharing
  // the dev server's dependency lock with an open dev session.
  preview: {
    host: '127.0.0.1',
    port: Number(process.env.TC_E2E_DASHBOARD_PORT ?? 5176),
    strictPort: true,
    proxy,
  },
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
  },
})
