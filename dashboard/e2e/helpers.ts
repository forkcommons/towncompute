import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import type { Page } from '@playwright/test'

/** The first admin created by the setup spec. */
export const ADMIN = {
  town: 'Riverton',
  name: 'Robin Admin',
  email: 'ux-admin@example.test',
  password: 'ux-redesign-password-123',
}

export const SCREENSHOT_DIR = 'C:/dev/phase-logs/ux/screens'

/** Empty towncompute_test so every run starts from a brand-new town. */
export function resetTestDatabase(): void {
  const databaseUrl = process.env.TC_TEST_DATABASE_URL
  if (!databaseUrl) {
    throw new Error('TC_TEST_DATABASE_URL is not set (see playwright.config.ts)')
  }
  const dashboardDir = fileURLToPath(new URL('..', import.meta.url))
  const cargoTargetDir = fileURLToPath(
    new URL('../service/target/ux', import.meta.url),
  )
  execFileSync(
    'cargo',
    [
      'run',
      '--quiet',
      '--manifest-path',
      '../service/Cargo.toml',
      '--bin',
      'towncompute-service',
      '--',
      'reset-test-db',
    ],
    {
      cwd: dashboardDir,
      env: {
        ...process.env,
        DATABASE_URL: databaseUrl,
        CARGO_TARGET_DIR: cargoTargetDir,
      },
      stdio: 'pipe',
      timeout: 600_000,
    },
  )
}

export async function screenshot(
  page: Page,
  name: string,
  width: number,
  height: number,
): Promise<void> {
  await page.setViewportSize({ width, height })
  await page.screenshot({ path: `${SCREENSHOT_DIR}/${name}-${width}.png` })
}
