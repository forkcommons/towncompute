import { expect, test } from '@playwright/test'

const EMAIL = 'e2e-staff@example.test'
const PASSWORD = process.env.TC_E2E_STAFF_PASSWORD
const SCREENSHOT_DIR = 'C:/dev/phase-logs/s9/screens'

test('the four staff screens load real data with zero console errors', async ({
  page,
}) => {
  if (!PASSWORD) {
    throw new Error('TC_E2E_STAFF_PASSWORD is not set')
  }
  const consoleErrors: string[] = []
  const pageErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => pageErrors.push(error.message))

  await page.goto('/signin')
  await page.getByLabel('Email').fill(EMAIL)
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByRole('heading', { name: 'Usage' })).toBeVisible()

  // Usage: real receipts from towncompute_dev, including a peer-routed row.
  const usageTable = page.getByTestId('usage-table')
  await expect(usageTable).toBeVisible()
  await expect(usageTable).toContainText('peer')
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/usage.png`,
    fullPage: true,
  })

  // Keys: real people, at least one with an active key.
  await page.getByRole('link', { name: 'Keys' }).click()
  const keysTable = page.getByTestId('keys-table')
  await expect(keysTable).toBeVisible()
  await expect(keysTable).toContainText('Active')
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/keys.png`,
    fullPage: true,
  })

  // Guest invites: create one, see the code once, then the listing row.
  await page.getByRole('link', { name: 'Guest invites' }).click()
  await page.getByRole('button', { name: 'Create invite' }).click()
  const invite = page.getByTestId('new-invite-code')
  await expect(invite).toBeVisible()
  await expect(invite.locator('code')).not.toBeEmpty()
  await expect(page.getByTestId('guests-table')).toBeVisible()
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/guests.png`,
    fullPage: true,
  })

  // Allowance: real accounts with a computed balance.
  await page.getByRole('link', { name: 'Allowance' }).click()
  const allowanceTable = page.getByTestId('allowance-table')
  await expect(allowanceTable).toBeVisible()
  await expect(allowanceTable.locator('tbody tr').first()).toBeVisible()
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/allowance.png`,
    fullPage: true,
  })

  expect(consoleErrors).toEqual([])
  expect(pageErrors).toEqual([])
})
