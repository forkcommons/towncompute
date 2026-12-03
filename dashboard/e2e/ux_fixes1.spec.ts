import { expect, test, type Page } from '@playwright/test'

const SCREENSHOT_DIR = 'C:/dev/phase-logs/ux3'

function rowWith(page: Page, text: string) {
  return page.locator('tbody tr').filter({ hasText: text })
}

test('people: admins read as Admin and a resident can be added and given a key', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/people')
  await expect(
    page.getByRole('heading', { name: 'People & keys' }),
  ).toBeVisible()

  // The admin is named by role, not by the person kind.
  const adminRow = rowWith(page, 'ux-admin@example.test')
  await expect(adminRow.locator('td').nth(2)).toHaveText('Admin')

  await page.getByRole('button', { name: 'Add person' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Add a person' }),
  ).toBeVisible()

  await page.locator('#person-name').fill('Rita Resident')
  await page.locator('#person-email').fill('rita@example.test')
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENSHOT_DIR}/people.png` })

  await page.getByRole('button', { name: 'Add person', exact: true }).last().click()

  const resident = rowWith(page, 'rita@example.test')
  await expect(resident).toBeVisible()
  await expect(resident.locator('td').nth(2)).toHaveText('Member')
  await expect(resident).toContainText('No key')
  await expect(resident.getByRole('button', { name: 'Make key' })).toBeVisible()

  // Make key works for the new person: the request is issued for them. The
  // service's LiteLLM is not reachable in tests, so answer it here.
  let keyCalls = 0
  await page.route('**/admin/people/*/key', async (route) => {
    keyCalls += 1
    expect(route.request().method()).toBe('POST')
    await route.fulfill({
      status: 200,
      contentType: 'application/json',
      body: JSON.stringify({ id: 'test-key', person_id: 'test-person' }),
    })
  })
  await resident.getByRole('button', { name: 'Make key' }).click()
  await expect.poll(() => keyCalls).toBe(1)
  await expect(page.locator('.error-text')).toHaveCount(0)
  await page.unroute('**/admin/people/*/key')

  expect(consoleErrors).toEqual([])
})

test('allowance: settings card saves the organization allowance rules', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/allowance')
  await expect(
    page.getByRole('heading', { name: 'Monthly allowance' }),
  ).toBeVisible()
  const card = page.getByTestId('org-settings-card')
  await expect(card).toBeVisible()
  await expect(card.getByLabel('Monthly allowance per person ($)')).toBeVisible()
  await expect(card.getByLabel('Mode', { exact: true })).toBeVisible()
  await expect(card.getByLabel('Remind at (% used)')).toBeVisible()
  await expect(card.getByLabel('Grace period (days)')).toBeVisible()

  await card.getByLabel('Monthly allowance per person ($)').fill('25.00')
  await card.getByLabel('Mode', { exact: true }).selectOption('enforce')
  await card.getByLabel('Remind at (% used)').fill('75')
  await card.getByLabel('Grace period (days)').fill('5')
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENSHOT_DIR}/allowance.png` })

  await card.getByRole('button', { name: 'Save settings' }).click()
  await expect(page.getByTestId('org-settings-status')).toContainText('Saved')

  // Saved on the server: a reload shows the same values.
  await page.reload()
  const reloaded = page.getByTestId('org-settings-card')
  await expect(
    reloaded.getByLabel('Monthly allowance per person ($)'),
  ).toHaveValue('25.00')
  await expect(reloaded.getByLabel('Mode', { exact: true })).toHaveValue('enforce')
  await expect(reloaded.getByLabel('Remind at (% used)')).toHaveValue('75')
  await expect(reloaded.getByLabel('Grace period (days)')).toHaveValue('5')

  expect(consoleErrors).toEqual([])
})

test('provider: Test connection keeps the saved model chosen when the server omits it', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  const name = 'UX Saved Model Provider'
  await page.goto('/providers')
  await page.getByRole('button', { name: 'Add provider' }).click()
  await page.locator('#provider-kind').selectOption('openai_compatible')
  await page.locator('#provider-label').fill(name)
  await page.locator('#provider-base-url').fill('http://127.0.0.1:5999/v1')
  await page.locator('#provider-model').fill('saved-model-x')
  await page.getByRole('button', { name: 'Save' }).click()

  const row = rowWith(page, name)
  await expect(row).toBeVisible()
  await row.getByRole('button', { name: 'Edit', exact: true }).click()

  // The server lists other models but not the one that is saved.
  await page.route('**/admin/overflow/*/test', async (route) => {
    await route.fulfill({
      status: 200,
      contentType: 'application/json',
      body: JSON.stringify({
        ok: true,
        status: 200,
        model_count: 1,
        models: ['other-model-y'],
      }),
    })
  })
  await page.getByRole('button', { name: 'Test connection' }).click()
  await expect(page.getByTestId('provider-test-result')).toContainText(
    'Connected',
  )

  // The saved model is still the chosen one and remains selectable.
  const model = page.locator('#provider-model')
  await expect(model).toHaveValue('saved-model-x')
  await expect(model.locator('option', { hasText: 'saved-model-x' })).toHaveCount(1)
  await expect(model.locator('option', { hasText: 'other-model-y' })).toHaveCount(1)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENSHOT_DIR}/provider-after-test.png` })
  await page.unroute('**/admin/overflow/*/test')

  // Clean up.
  await page.getByRole('button', { name: 'Cancel' }).click()
  await row.getByRole('button', { name: 'Remove', exact: true }).click()
  await page
    .getByRole('dialog', { name: 'Remove this provider?' })
    .getByRole('button', { name: 'Remove provider' })
    .click()
  await expect(rowWith(page, name)).toHaveCount(0)

  expect(consoleErrors).toEqual([])
})
