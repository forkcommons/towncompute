import { createHmac } from 'node:crypto'
import { expect, test } from '@playwright/test'
import type { Browser, Page } from '@playwright/test'
import { ADMIN } from './helpers'

/**
 * Same invite flow as `helpers.freshStaff`, but opens the link on this
 * dashboard's origin. Later specs save a public address (the service port) in
 * the setup wizard, and the shared helper would open that instead.
 */
async function freshStaffHere(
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

  const path = new URL(link).pathname
  const origin = new URL(adminPage.url()).origin
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto(`${origin}${path}`)
  await page.locator('#invite-name').fill(`E2E ${label}`)
  await page.locator('#invite-password').fill(password)
  await page.locator('#invite-confirm').fill(password)
  await page.getByRole('button', { name: 'Create my account' }).click()
  await expect(page).toHaveURL(/\/activity$/)
  return { page, email, password }
}

function base32Decode(secret: string): Buffer {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  let bits = ''
  for (const character of secret.replace(/[^A-Z2-7]/gi, '').toUpperCase()) {
    const index = alphabet.indexOf(character)
    if (index < 0) continue
    bits += index.toString(2).padStart(5, '0')
  }
  const bytes: number[] = []
  for (let offset = 0; offset + 8 <= bits.length; offset += 8) {
    bytes.push(Number.parseInt(bits.slice(offset, offset + 8), 2))
  }
  return Buffer.from(bytes)
}

/** The six-digit code an authenticator app would show, optionally one step on. */
function totp(secret: string, offsetSteps = 0): string {
  const counter = Math.floor(Date.now() / 1000 / 30) + offsetSteps
  const message = Buffer.alloc(8)
  message.writeBigUInt64BE(BigInt(counter))
  const digest = createHmac('sha1', base32Decode(secret)).update(message).digest()
  const offset = digest[digest.length - 1] & 0x0f
  const value =
    (((digest[offset] & 0x7f) << 24) |
      (digest[offset + 1] << 16) |
      (digest[offset + 2] << 8) |
      digest[offset + 3]) %
    1_000_000
  return String(value).padStart(6, '0')
}

test('turn on two-step sign-in, then sign in with a code', async ({ page }) => {
  await page.goto('/security')
  await page.getByRole('button', { name: 'Turn on two-step sign-in' }).click()

  const secret = (await page.getByTestId('two-step-secret').innerText())
    .replace(/\s+/g, '')
    .trim()
  expect(secret.length).toBeGreaterThan(15)

  await page.locator('#two-step-confirm').fill(totp(secret))
  await page.getByRole('button', { name: 'Turn on two-step sign-in' }).click()

  const codes = page.getByTestId('recovery-codes').locator('li')
  await expect(codes).toHaveCount(10)
  await page.getByRole('button', { name: 'I saved my codes' }).click()
  await expect(page).toHaveURL(/\/activity$/)

  // Sign out and sign in again: the password step asks for the code. Clear the
  // browser cookie rather than clicking Sign out, so the session saved in the
  // shared storage state stays valid for the other specs.
  await page.context().clearCookies()
  await page.goto('/signin')
  await expect(page.locator('#signin-email')).toBeVisible()
  await page.locator('#signin-email').fill(ADMIN.email)
  await page.locator('#signin-password').fill(ADMIN.password)
  await page.getByRole('button', { name: 'Sign in' }).click()

  await expect(page.getByRole('heading', { name: 'Enter your sign-in code' })).toBeVisible()
  // One step on from the code used to confirm setup, so it is not a replay.
  await page.locator('#signin-two-step').fill(totp(secret, 1))
  await page.getByRole('button', { name: 'Continue' }).click()
  // This admin has not finished the setup wizard, so sign-in continues there
  // (the same rule the password-only sign-in follows).
  await expect(page).toHaveURL(/\/setup$|\/activity$/)

  // Leave the shared admin account as it was for the rest of the suite.
  await page.goto('/security')
  await page.locator('#two-step-password').fill(ADMIN.password)
  await page.getByRole('button', { name: 'Turn off two-step sign-in' }).click()
  await expect(
    page.getByRole('button', { name: 'Turn on two-step sign-in' }),
  ).toBeVisible()
})

test('five wrong passwords lock the account; an admin unlocks it', async ({
  browser,
  page,
}) => {
  const staff = await freshStaffHere(browser, page, 'lockout')
  await staff.page.getByRole('button', { name: 'Sign out' }).click()
  await expect(staff.page).toHaveURL(/\/signin$/)

  for (let attempt = 0; attempt < 5; attempt += 1) {
    await staff.page.locator('#signin-email').fill(staff.email)
    await staff.page.locator('#signin-password').fill('wrong-password')
    await staff.page.getByRole('button', { name: 'Sign in' }).click()
    await expect(staff.page.getByRole('alert')).toContainText(
      'That email and password did not match.',
    )
  }

  // The sixth try is refused before the password is looked at.
  await staff.page.locator('#signin-email').fill(staff.email)
  await staff.page.locator('#signin-password').fill('wrong-password')
  await staff.page.getByRole('button', { name: 'Sign in' }).click()
  await expect(staff.page.getByRole('alert')).toContainText(
    'Too many wrong passwords',
  )

  await page.goto('/staff')
  const row = page.getByRole('row', { name: new RegExp(staff.email) })
  await expect(row.getByTestId('staff-locked')).toContainText('Locked until')
  await row.getByRole('button', { name: 'Unlock' }).click()
  await expect(page.getByText(/can sign in again/)).toBeVisible()

  await staff.page.locator('#signin-email').fill(staff.email)
  await staff.page.locator('#signin-password').fill(staff.password)
  await staff.page.getByRole('button', { name: 'Sign in' }).click()
  await expect(staff.page).toHaveURL(/\/activity$/)
  await staff.page.context().close()
})

test('staff activity page lists actions, filters and offers a CSV', async ({
  page,
}) => {
  await page.goto('/staff-activity')
  await expect(page.getByRole('heading', { name: 'Staff activity' })).toBeVisible()
  await expect(page.getByTestId('audit-table')).toBeVisible()

  await page.locator('#audit-action').selectOption('staff_invited')
  await expect(page.getByTestId('audit-table')).toContainText('Staff invited')
  await expect(page.getByTestId('audit-table')).not.toContainText('Sign-in')

  const csv = page.getByRole('link', { name: 'Download CSV' })
  await expect(csv).toHaveAttribute('href', /\/admin\/audit\.csv/)
})
