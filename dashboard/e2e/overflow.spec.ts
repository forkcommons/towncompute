import { expect, test, type Page } from '@playwright/test'

const EMAIL = 'e2e-staff@example.test'
const PASSWORD = process.env.TC_E2E_STAFF_PASSWORD
const SCREENSHOT = 'C:/dev/phase-logs/s8b/overflow.png'

async function addProvider(
  page: Page,
  fields: {
    kind: string
    label: string
    baseUrl: string
    model: string
    apiVersion?: string
    apiKey?: string
  },
) {
  await page.getByLabel('Type').selectOption(fields.kind)
  await page.getByLabel('Name').fill(fields.label)
  await page.getByLabel('Base URL').fill(fields.baseUrl)
  await page.getByLabel(/^(Model|Deployment)$/).fill(fields.model)
  if (fields.apiVersion) {
    await page.getByLabel('API version').fill(fields.apiVersion)
  }
  if (fields.apiKey) {
    await page.getByLabel(/^API key/).fill(fields.apiKey)
  }
  await page.getByRole('button', { name: 'Add provider' }).click()
  await expect(rowFor(page, fields.label)).toBeVisible()
}

function rowFor(page: Page, label: string) {
  return page
    .getByTestId('overflow-table')
    .locator('tbody tr')
    .filter({ hasText: label })
}

async function deleteE2eProviders(page: Page) {
  for (;;) {
    const rows = page
      .getByTestId('overflow-table')
      .locator('tbody tr')
      .filter({ hasText: 'E2E ' })
    const count = await rows.count()
    if (count === 0) return
    await rows.first().getByRole('button', { name: 'Delete' }).click()
    await expect(
      page
        .getByTestId('overflow-table')
        .locator('tbody tr')
        .filter({ hasText: 'E2E ' }),
    ).toHaveCount(count - 1)
  }
}

test('overflow providers: add each kind with fake keys, reorder, key set', async ({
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
  page.on('dialog', (dialog) => void dialog.accept())

  await page.goto('/signin')
  await page.getByLabel('Email').fill(EMAIL)
  await page.getByLabel('Password').fill(PASSWORD)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page.getByRole('heading', { name: 'Usage' })).toBeVisible()

  await page.getByRole('link', { name: 'Overflow providers' }).click()
  await expect(
    page.getByRole('heading', { name: 'Settings → Overflow providers' }),
  ).toBeVisible()
  await expect(page.getByTestId('overflow-table')).toBeVisible()

  // Leave a clean slate for this spec only.
  await deleteE2eProviders(page)

  await addProvider(page, {
    kind: 'coop',
    label: 'E2E Co-op',
    baseUrl: 'https://example.invalid/v1',
    model: 'e2e-model',
    apiKey: 'sk-fake-coop-1111',
  })
  await addProvider(page, {
    kind: 'ollama',
    label: 'E2E Ollama',
    baseUrl: 'http://127.0.0.1:11434',
    model: 'phi4-mini:latest',
  })
  await addProvider(page, {
    kind: 'azure_openai',
    label: 'E2E Azure',
    baseUrl: 'https://example.openai.azure.com',
    model: 'e2e-deployment',
    apiVersion: '2024-10-21',
    apiKey: 'sk-fake-azure-3333',
  })

  // Keys are write-only: the table only acknowledges their last four.
  await expect(rowFor(page, 'E2E Co-op')).toContainText('Key set (…1111)')
  await expect(rowFor(page, 'E2E Azure')).toContainText('Key set (…3333)')
  await expect(rowFor(page, 'E2E Ollama')).toContainText('No key needed')

  // Reorder: Azure moves up one place at a time (the list reloads between).
  const labels = () =>
    page
      .getByTestId('overflow-table')
      .locator('tbody tr td:nth-child(2) strong')
      .allTextContents()

  await rowFor(page, 'E2E Azure')
    .getByRole('button', { name: 'Move E2E Azure up' })
    .click()
  await expect
    .poll(async () => (await labels()).indexOf('E2E Azure'))
    .toBeLessThan(3)
  await rowFor(page, 'E2E Azure')
    .getByRole('button', { name: 'Move E2E Azure up' })
    .click()
  await expect
    .poll(async () => {
      const order = await labels()
      return order.indexOf('E2E Azure') < order.indexOf('E2E Co-op')
    })
    .toBe(true)

  await page.screenshot({ path: SCREENSHOT, fullPage: true })

  // Do not leave fake providers in the dev database.
  await deleteE2eProviders(page)

  expect(consoleErrors).toEqual([])
  expect(pageErrors).toEqual([])
})
