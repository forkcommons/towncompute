import { readFileSync } from 'node:fs'
import { delimiter } from 'node:path'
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

// The screenshot tour gets its own throwaway database on the same PostgreSQL.
const BASE_TEST_URL = envValue('TEST_DATABASE_URL')
if (!BASE_TEST_URL || !BASE_TEST_URL.includes('towncompute_test')) {
  throw new Error('TEST_DATABASE_URL must point at towncompute_test for the e2e suite')
}
const TEST_DATABASE_URL = BASE_TEST_URL.replace(
  /\/towncompute_test(\?|$)/,
  '/towncompute_test_uxpass$1',
)
process.env.TC_TEST_DATABASE_URL = TEST_DATABASE_URL

const SERVICE_PORT = process.env.TC_UX_SERVICE_PORT ?? '8094'
const DASHBOARD_PORT = process.env.TC_UX_DASHBOARD_PORT ?? '5175'
const STUB_LUCID_PORT = process.env.TC_UX_STUB_PORT ?? '8198'
const STUB_LUCID_URL = `http://127.0.0.1:${STUB_LUCID_PORT}/v1`
const TOKEN_FILE = fileURLToPath(new URL('./e2e/.ux-lucid-token', import.meta.url))
process.env.TOWNCOMPUTE_LUCID_URL = STUB_LUCID_URL
const SERVICE_URL = `http://127.0.0.1:${SERVICE_PORT}`
const DASHBOARD_URL = `http://127.0.0.1:${DASHBOARD_PORT}`
const CARGO_TARGET_DIR = fileURLToPath(
  new URL('../service/target/uxpass', import.meta.url),
)

export default defineConfig({
  testDir: './e2e',
  testMatch: /ux_shots\.spec\.ts/,
  timeout: 900_000,
  retries: 0,
  fullyParallel: false,
  workers: 1,
  reporter: 'line',
  use: {
    baseURL: DASHBOARD_URL,
    headless: true,
    actionTimeout: 20_000,
    navigationTimeout: 30_000,
  },
  webServer: [
    {
      command: `node e2e/ux_lucid_stub.mjs "${TOKEN_FILE}"`,
      url: `http://127.0.0.1:${STUB_LUCID_PORT}/health`,
      timeout: 30_000,
      reuseExistingServer: false,
      env: { ...process.env, TC_STUB_PORT: STUB_LUCID_PORT },
    },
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
        TOWNCOMPUTE_LUCID_URL: STUB_LUCID_URL,
        TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE: TOKEN_FILE,
        // So the backup record is made by the real pg_dump, not an error.
        // Use the platform's path separator so this also runs on Linux CI.
        PATH: [
          // Where pg_dump is, when it is not already on the PATH.
          process.env.TOWNCOMPUTE_PG_BIN_DIR,
          process.env.PATH,
        ]
          .filter(Boolean)
          .join(delimiter),
      },
    },
    {
      command: `pnpm exec vite preview --port ${DASHBOARD_PORT} --strictPort`,
      url: DASHBOARD_URL,
      timeout: 120_000,
      reuseExistingServer: false,
      env: { ...process.env, TC_SERVICE_URL: SERVICE_URL },
    },
  ],
})
