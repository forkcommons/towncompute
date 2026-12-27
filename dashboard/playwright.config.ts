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

// Which browser runs the suite. One per run, each on a fresh database:
// TC_E2E_BROWSER=firefox or webkit (`playwright install` it first).
const BROWSERS = ['chromium', 'firefox', 'webkit'] as const
const BROWSER =
  BROWSERS.find((name) => name === (process.env.TC_E2E_BROWSER ?? 'chromium'))
if (!BROWSER) {
  throw new Error(`TC_E2E_BROWSER must be one of ${BROWSERS.join(', ')}`)
}

const SERVICE_PORT = process.env.TC_E2E_SERVICE_PORT ?? '8095'
const DASHBOARD_PORT = process.env.TC_E2E_DASHBOARD_PORT ?? '5176'
const STUB_LUCID_PORT = process.env.TC_E2E_STUB_PORT ?? '8199'
const REAL_LUCID = process.env.TC_REAL_LUCID === '1'
const STUB_LUCID_URL = `http://127.0.0.1:${STUB_LUCID_PORT}/v1`
const TOKEN_FILE = fileURLToPath(new URL('./e2e/.lucid-token', import.meta.url))
// The reset helper (run inside a spec) reads TOWNCOMPUTE_LUCID_URL too, so it
// repoints the test database at the same AI engine the service uses.
if (!REAL_LUCID) process.env.TOWNCOMPUTE_LUCID_URL = STUB_LUCID_URL
const SERVICE_URL =
  process.env.TC_E2E_SERVICE_URL ?? `http://127.0.0.1:${SERVICE_PORT}`
// For the spec that opens the hub the way a phone on the network does.
process.env.TC_E2E_SERVED_URL = SERVICE_URL
const DASHBOARD_URL =
  process.env.TC_E2E_DASHBOARD_URL ?? `http://127.0.0.1:${DASHBOARD_PORT}`
const DASHBOARD_COMMAND =
  process.env.TC_E2E_DASHBOARD_CMD ??
  `pnpm exec vite preview --port ${DASHBOARD_PORT} --strictPort`
// The coordinator's service keeps target/debug locked; build ours beside it.
const CARGO_TARGET_DIR = fileURLToPath(
  new URL('../service/target/r2', import.meta.url),
)

export default defineConfig({
  testDir: './e2e',
  // The UX screenshot tour has its own config, ports and throwaway database.
  testIgnore: /ux_shots\.spec\.ts/,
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
    {
      name: 'setup',
      testMatch: /first_run_setup\.spec\.ts/,
      use: { browserName: BROWSER },
    },
    {
      name: BROWSER,
      testIgnore: /first_run_setup\.spec\.ts|ux_shots\.spec\.ts/,
      dependencies: ['setup'],
      use: { browserName: BROWSER, storageState: 'e2e/.auth/admin.json' },
    },
  ],
  webServer: [
    // A stand-in for LUCID, so no test ever changes the real AI engine.
    // Skipped for the one read-only real-LUCID check.
    ...(REAL_LUCID
      ? []
      : [
          {
            command: `node e2e/lucid-stub.mjs "${TOKEN_FILE}"`,
            url: `http://127.0.0.1:${STUB_LUCID_PORT}/health`,
            timeout: 30_000,
            reuseExistingServer: false,
            env: { ...process.env, TC_STUB_PORT: STUB_LUCID_PORT },
          },
        ]),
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
        // Serve the built dashboard too, as an installed hub does.
        TOWNCOMPUTE_DASHBOARD_DIR: fileURLToPath(new URL('./dist', import.meta.url)),
        // The stub engine (or the real one for the read-only check).
        ...(REAL_LUCID
          ? {}
          : {
              TOWNCOMPUTE_LUCID_URL: STUB_LUCID_URL,
              TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE: TOKEN_FILE,
            }),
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
