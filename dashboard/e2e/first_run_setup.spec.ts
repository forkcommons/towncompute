import { expect, test } from '@playwright/test'
import { ADMIN, SCREENSHOT_DIR, resetTestDatabase } from './helpers'

test.describe.configure({ mode: 'serial' })

test.beforeAll(() => {
  resetTestDatabase()
})

test('first_run_setup: a brand-new organization is sent to setup and creates an admin', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  // Any page redirects to setup while there is no staff account.
  await page.goto('/')
  await expect(page).toHaveURL(/\/setup$/)
  await expect(
    page.getByRole('heading', { name: 'Set up TownCompute' }),
  ).toBeVisible()

  await page.locator('#setup-org').fill(ADMIN.org)
  await page.locator('#setup-name').fill(ADMIN.name)
  await page.locator('#setup-email').fill(ADMIN.email)
  await page.locator('#setup-password').fill(ADMIN.password)
  await expect(page.getByTestId('password-strength')).toContainText(
    'Password strength',
  )
  await page.locator('#setup-confirm').fill(ADMIN.password)

  await page.screenshot({ path: `${SCREENSHOT_DIR}/setup-1440.png` })
  await page.setViewportSize({ width: 1024, height: 768 })
  await page.screenshot({ path: `${SCREENSHOT_DIR}/setup-1024.png` })
  await page.setViewportSize({ width: 1440, height: 900 })

  await page.getByRole('button', { name: 'Create my account' }).click()

  await expect(page).toHaveURL(/\/activity$/)
  await expect(page.getByRole('heading', { name: 'Activity' })).toBeVisible()
  await expect(page.locator('.topbar .org')).toHaveText(ADMIN.org)
  await expect(page.locator('.topbar .who')).toContainText(ADMIN.name)

  // Once the admin exists, /setup is the setup wizard and resumes at the
  // address step; the first-run form is closed.
  await page.goto('/setup')
  await expect(page).toHaveURL(/\/setup$/)
  await expect(page.getByRole('heading', { name: 'Address' })).toBeVisible()

  // Save the session so the other specs start signed in.
  await page.context().storageState({ path: 'e2e/.auth/admin.json' })

  expect(consoleErrors).toEqual([])
})
