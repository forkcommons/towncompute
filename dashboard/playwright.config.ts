import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { defineConfig } from '@playwright/test'

// Load only the E2E staff password from the repo-root .env (never printed).
if (!process.env.TC_E2E_STAFF_PASSWORD) {
  try {
    const envPath = fileURLToPath(new URL('../.env', import.meta.url))
    const env = readFileSync(envPath, 'utf8')
    for (const line of env.split(/\r?\n/)) {
      const match = /^TC_E2E_STAFF_PASSWORD=(.*)$/.exec(line)
      if (match) process.env.TC_E2E_STAFF_PASSWORD = match[1]
    }
  } catch {
    // The spec fails with a clear message when the password is missing.
  }
}

export default defineConfig({
  testDir: './e2e',
  timeout: 60_000,
  retries: 0,
  use: {
    baseURL: 'http://127.0.0.1:5173',
    headless: true,
  },
  reporter: 'line',
})
