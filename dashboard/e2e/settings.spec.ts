import { expect, test } from '@playwright/test'

const EMAIL = 'e2e-staff@example.test'
const PASSWORD = process.env.TC_E2E_STAFF_PASSWORD

test('co-op settings save shows the key is set without echoing it', async ({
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

  await page.getByRole('link', { name: 'Co-op overflow' }).click()
  await expect(
    page.getByRole('heading', { name: 'Settings → Co-op overflow' }),
  ).toBeVisible()

  // The form is prefilled from the seeded provider_settings row.
  await expect(page.getByLabel('Base URL')).toHaveValue(
    'https://gateway.inference.coop/v1',
  )

  await page.getByLabel('Model').fill('glm-flash-green')
  await page.getByLabel('API key').fill('sk-test-e2e-4242')
  await page.getByLabel('Enabled').check()
  await page.getByRole('button', { name: 'Save' }).click()

  // The stored key is acknowledged by its last four characters only.
  await expect(page.getByTestId('coop-key-status')).toHaveText(
    'Key set (…4242)',
  )
  await expect(page.getByLabel('API key')).toHaveValue('')

  await page.screenshot({
    path: 'C:/dev/phase-logs/s8/settings.png',
    fullPage: true,
  })

  // Leave the dev setting disabled.
  await page.getByLabel('Enabled').uncheck()
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.getByText('Saved.')).toBeVisible()

  expect(consoleErrors).toEqual([])
  expect(pageErrors).toEqual([])
})
