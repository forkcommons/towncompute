import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

// The dashboard talks to the service over HTTP only. In dev the Vite server
// proxies the cookie-authenticated service paths, keeping requests same-origin.
// E2E runs point this at their own service with TC_SERVICE_URL.
const service = process.env.TC_SERVICE_URL ?? 'http://127.0.0.1:8090'

const proxy = {
  '/auth': service,
  '/admin': service,
  // `/setup` is both a dashboard page (GET) and the setup API (POST).
  '/setup': {
    target: service,
    bypass: (req: { method?: string; url?: string }) =>
      req.method === 'GET' && /^\/setup\/?(\?|$)/.test(req.url ?? '')
        ? '/index.html'
        : undefined,
  },
  '/v1': service,
  // Only the redeem API call goes to the service. `/guest/<code>` is the
  // public page and is served by the SPA fallback like any other route.
  '/guest/redeem': service,
}

export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy,
  },
  // `vite preview` serves the built dashboard; E2E uses it to avoid sharing
  // the dev server's dependency lock with an open dev session.
  preview: {
    host: '127.0.0.1',
    port: 5176,
    proxy,
  },
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
  },
})
