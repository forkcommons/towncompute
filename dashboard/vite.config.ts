import react from '@vitejs/plugin-react'
import { defineConfig } from 'vitest/config'

const service = 'http://127.0.0.1:8090'

// The dashboard talks to the service over HTTP only. In dev the Vite server
// proxies the cookie-authenticated service paths, keeping requests same-origin.
export default defineConfig({
  plugins: [react()],
  server: {
    host: '127.0.0.1',
    port: 5173,
    proxy: {
      '/auth': service,
      '/admin': service,
      '/v1': service,
    },
  },
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
  },
})
