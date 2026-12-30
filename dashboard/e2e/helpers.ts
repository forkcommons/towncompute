import { execFileSync } from 'node:child_process'
import { fileURLToPath } from 'node:url'
import { expect, test } from '@playwright/test'
import type { Browser, Page } from '@playwright/test'
import { screens } from './screens'

/** The first admin created by the setup spec. */
export const ADMIN = {
  org: 'Riverton',
  name: 'Robin Admin',
  email: 'ux-admin@example.test',
  password: 'ux-redesign-password-123',
}

export const SCREENSHOT_DIR = screens('ux2')

/**
 * Headers for Playwright's API request context (`page.request`, `request`,
 * `context.request`). Unlike a browser fetch, it sends no `Origin`, and the
 * service's CSRF guard refuses a cookie request without one. This adds the
 * dashboard's own origin, taken from the project's baseURL.
 */
export function browserRequestHeaders(
  headers?: Record<string, string>,
): Record<string, string> {
  const baseURL = test.info().project.use.baseURL
  if (!baseURL) {
    throw new Error('baseURL is not set; the Playwright config must set it')
  }
  return { Origin: new URL(baseURL).origin, ...headers }
}

/** Empty towncompute_test so every run starts from a brand-new database. */
export function resetTestDatabase(): void {
  const databaseUrl = process.env.TC_TEST_DATABASE_URL
  if (!databaseUrl) {
    throw new Error('TC_TEST_DATABASE_URL is not set (see playwright.config.ts)')
  }
  const dashboardDir = fileURLToPath(new URL('..', import.meta.url))
  const cargoTargetDir = fileURLToPath(
    new URL('../service/target/r2', import.meta.url),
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

/**
 * Make a brand-new staff member through the real invite flow and return their
 * signed-in page. Guest invites are limited to one per person per 30 days, so
 * each spec that needs a guest starts with its own inviter.
 */
export async function freshStaff(
  browser: Browser,
  adminPage: Page,
  label: string,
): Promise<{ page: Page; email: string; password: string }> {
  const email = `e2e-${label}-${Date.now()}@example.test`
  const password = `e2e-${label}-password-123`
  await adminPage.goto('/staff')
  await adminPage.getByRole('button', { name: 'Invite staff' }).click()
  await adminPage.locator('#invite-email').fill(email)
  await adminPage.locator('#invite-role').selectOption('staff')
  await adminPage.getByRole('button', { name: 'Make invite link' }).click()
  const link = await adminPage
    .getByTestId('invite-link')
    .locator('input')
    .inputValue()
  await adminPage.getByRole('button', { name: 'Done' }).click()

  const context = await browser.newContext()
  const page = await context.newPage()
  // The link carries whatever public address an earlier spec saved.
  await page.goto(link.replace(/^https?:\/\/[^/]+/, new URL(adminPage.url()).origin))
  await page.locator('#invite-name').fill(`E2E ${label}`)
  await page.locator('#invite-password').fill(password)
  await page.locator('#invite-confirm').fill(password)
  await page.getByRole('button', { name: 'Create my account' }).click()
  await expect(page).toHaveURL(/\/activity$/, { timeout: 30_000 })
  return { page, email, password }
}

/**
 * A member or guest lands on the welcome page and accepts the notice. A member
 * then saves the backup code of their chat lock; this returns it.
 */
export async function acceptNotice(page: Page): Promise<string | null> {
  await expect(page).toHaveURL(/\/welcome$/, { timeout: 30_000 })
  await page.getByRole('button', { name: /^(I agree|Acepto)$/ }).click()
  await expect(page).toHaveURL(/\/chat$/, { timeout: 30_000 })
  return passChatLock(page)
}

/**
 * Confirm the backup code (a member) or the warning (a guest) when the chat
 * page shows one, and reach the chat.
 */
export async function passChatLock(page: Page): Promise<string | null> {
  const shown = page.getByTestId('chat-backup-code')
  const input = page.locator('#chat-input')
  const guest = page.getByRole('button', { name: /^(I understand|Entiendo)$/ })
  await expect(shown.or(input).or(guest)).toBeVisible({ timeout: 20_000 })
  if (await guest.isVisible()) await guest.click()
  let code: string | null = null
  if (await shown.isVisible()) {
    code = (await shown.innerText()).trim()
    const next = page.getByRole('button', { name: /^(Continue|Continuar)$/ })
    await expect(next).toBeDisabled()
    await page.getByRole('checkbox').check()
    await next.click()
  }
  await expect(input).toBeVisible({ timeout: 20_000 })
  return code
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
