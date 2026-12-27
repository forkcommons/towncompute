import { expect, test, type Page } from '@playwright/test'
import { screenshot } from './helpers'

const FAKE_KEY = 'sk-ux-test-1234567890abcd'
const NAME = 'UX Test Co-op'

function providerRow(page: Page, text: string) {
  return page
    .getByTestId('providers-table')
    .locator('tbody tr')
    .filter({ hasText: text })
}

test('backup_provider_add_edit_with_paste: defaults, paste, save, reload, keep values on error', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  // The deliberate 500 below is expected; everything else must be clean.
  let expectingServerError = false
  page.on('console', (message) => {
    if (message.type() === 'error' && !expectingServerError) {
      consoleErrors.push(message.text())
    }
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/providers')
  await expect(
    page.getByRole('heading', { name: 'Backup AI services' }),
  ).toBeVisible()

  await page.getByRole('button', { name: 'Add a backup service' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Add a backup service' }),
  ).toBeVisible()

  // Choosing Co-op fills the address and a model choice.
  await page.locator('#provider-kind').selectOption('coop')
  await expect(page.locator('#provider-label')).toHaveValue('Inference Co-op')
  await expect(page.locator('#provider-base-url')).toHaveValue(
    'https://gateway.inference.coop/v1',
  )
  await expect(page.locator('#provider-model')).toHaveValue(
    'deepseek-flash-green',
  )

  await page.locator('#provider-label').fill(NAME)

  // Paste a fake key with a real paste event (not typing). The key is copied
  // with the keyboard from a field made for it: not every browser lets a test
  // write to the clipboard, and on a Mac the paste key is not Control.
  await page.evaluate((key) => {
    const source = document.createElement('input')
    source.id = 'copy-source'
    source.value = key
    document.querySelector('[role="dialog"]')!.append(source)
    source.focus()
    source.select()
  }, FAKE_KEY)
  await page.keyboard.press('ControlOrMeta+C')
  await page.evaluate(() => document.getElementById('copy-source')!.remove())
  await page.getByTestId('provider-key').click()
  await page.keyboard.press('ControlOrMeta+V')
  await expect(page.getByTestId('provider-key')).toHaveValue(FAKE_KEY)

  await page.locator('#provider-enabled').check()
  await page.getByRole('button', { name: 'Save' }).click()

  const row = providerRow(page, NAME)
  await expect(row).toBeVisible()
  await expect(row).toContainText('Key saved ••••abcd')
  await expect(row.locator('.pill')).toHaveText('Ready')

  // Saved on the server: a reload still shows it.
  await page.reload()
  const reloaded = providerRow(page, NAME)
  await expect(reloaded).toContainText('Key saved ••••abcd')
  await expect(reloaded.locator('.pill')).toHaveText('Ready')

  // Edit opens the same panel and never echoes the key.
  await reloaded.getByRole('button', { name: 'Edit', exact: true }).click()
  await expect(page.getByTestId('key-saved')).toContainText(
    'Key saved ••••abcd',
  )
  await expect(page.getByRole('button', { name: 'Replace key' })).toBeVisible()
  await page.locator('#provider-label').fill(`${NAME} edited`)
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(providerRow(page, `${NAME} edited`)).toBeVisible()

  // A server error leaves the panel open with exactly what was typed.
  expectingServerError = true
  let intercepted = 0
  await page.route('**/admin/overflow/*', async (route) => {
    if (route.request().method() === 'PUT' && intercepted === 0) {
      intercepted += 1
      await route.fulfill({
        status: 500,
        contentType: 'application/json',
        body: JSON.stringify({ error: 'Something broke while saving' }),
      })
      return
    }
    await route.continue()
  })
  await providerRow(page, `${NAME} edited`)
    .getByRole('button', { name: 'Edit', exact: true })
    .click()
  await page.locator('#provider-label').fill('Server error keeps this')
  await page.getByRole('button', { name: 'Save' }).click()
  await expect(page.locator('.form-error')).toContainText(
    'Something broke while saving',
  )
  await expect(page.locator('#provider-label')).toHaveValue(
    'Server error keeps this',
  )
  await expect(
    page.getByRole('dialog', { name: /Edit/ }),
  ).toBeVisible()
  await page.unroute('**/admin/overflow/*')
  expectingServerError = false
  await page.getByRole('button', { name: 'Cancel' }).click()

  // Screenshot the panel open on the fake provider at both widths.
  await page.reload()
  await providerRow(page, `${NAME} edited`)
    .getByRole('button', { name: 'Edit', exact: true })
    .click()
  await screenshot(page, 'provider-panel', 1440, 900)
  await screenshot(page, 'provider-panel', 1024, 768)
  await page.getByRole('button', { name: 'Cancel' }).click()

  // Do not leave the fake provider behind in the test database.
  for (;;) {
    const rows = providerRow(page, 'UX Test')
    const count = await rows.count()
    if (count === 0) break
    await rows.first().getByRole('button', { name: 'Remove', exact: true }).click()
    await page
      .getByRole('dialog', { name: 'Remove this provider?' })
      .getByRole('button', { name: 'Remove provider' })
      .click()
    await expect(providerRow(page, 'UX Test')).toHaveCount(count - 1)
  }

  expect(consoleErrors).toEqual([])
})
