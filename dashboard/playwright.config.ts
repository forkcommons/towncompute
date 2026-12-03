import { readFileSync } from 'node:fs'
import { fileURLToPath } from 'node:url'
import { defineConfig } from '@playwright/test'

/** Read one value from the repo-root .env without printing anything else. */
function envValue(key: string): string | undefined {
  if (process.env[key]) return process.env[key]
  try {
    const envPath = fileURLToPath(new URL('../.env', import.meta.url))
    const env = readFileSync(envPath, 'utf8')
    for (const line of env.split(/\r?\n/)) {
      const match = new RegExp(`^${key}=(.*)$`).exec(line)
      if (match) return match[1].trim()
    }
  } catch {
    // fall through
  }
  return undefined
}

const TEST_DATABASE_URL = envValue('TEST_DATABASE_URL')
if (!TEST_DATABASE_URL || !TEST_DATABASE_URL.includes('towncompute_test')) {
  throw new Error(
    'TEST_DATABASE_URL must point at towncompute_test for the e2e suite',
  )
}
process.env.TC_TEST_DATABASE_URL = TEST_DATABASE_URL

const SERVICE_PORT = process.env.TC_E2E_SERVICE_PORT ?? '8091'
const DASHBOARD_PORT = process.env.TC_E2E_DASHBOARD_PORT ?? '5174'
const SERVICE_URL =
  process.env.TC_E2E_SERVICE_URL ?? `http://127.0.0.1:${SERVICE_PORT}`
const DASHBOARD_URL =
  process.env.TC_E2E_DASHBOARD_URL ?? `http://127.0.0.1:${DASHBOARD_PORT}`
const DASHBOARD_COMMAND =
  process.env.TC_E2E_DASHBOARD_CMD ??
  `pnpm exec vite --port ${DASHBOARD_PORT} --strictPort --bypass-lock`
// The coordinator's service keeps target/debug locked; build ours beside it.
const CARGO_TARGET_DIR = fileURLToPath(
  new URL('../service/target/ux', import.meta.url),
)

export default defineConfig({
  testDir: './e2e',
  timeout: 60_000,
  retries: 0,
  fullyParallel: false,
  workers: 1,
  reporter: 'line',
  use: {
    baseURL: DASHBOARD_URL,
    headless: true,
  },
  projects: [
    // Creates the first admin and saves the signed-in state for the rest.
    { name: 'setup', testMatch: /first_run_setup\.spec\.ts/ },
    {
      name: 'chromium',
      testIgnore: /first_run_setup\.spec\.ts/,
      dependencies: ['setup'],
      use: { storageState: 'e2e/.auth/admin.json' },
    },
  ],
  webServer: [
    {
      command:
        'cargo run --quiet --manifest-path ../service/Cargo.toml --bin towncompute-service',
      url: `${SERVICE_URL}/health`,
      timeout: 600_000,
      reuseExistingServer: false,
      env: {
        ...process.env,
        DATABASE_URL: TEST_DATABASE_URL,
        BIND_ADDR: `127.0.0.1:${SERVICE_PORT}`,
        TOWNCOMPUTE_COOKIE_SECURE: '0',
        RUST_LOG: 'warn',
        CARGO_TARGET_DIR,
        // Keep test models out of a shared gateway (see harden1).
        ...(process.env.TC_E2E_PREFIX
          ? { TOWNCOMPUTE_LITELLM_PREFIX: process.env.TC_E2E_PREFIX }
          : {}),
      },
    },
    {
      command: DASHBOARD_COMMAND,
      url: DASHBOARD_URL,
      timeout: 120_000,
      reuseExistingServer: false,
      env: {
        ...process.env,
        TC_SERVICE_URL: SERVICE_URL,
      },
    },
  ],
})
