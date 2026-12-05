import { expect, test } from '@playwright/test'

/**
 * Part C: the Automatic certificate (Let's Encrypt) choice in Settings and the
 * setup wizard. The token is write-only: after a save the field is empty and
 * the settings API never returns it. The issue route is mocked so the test
 * never calls Let's Encrypt; the failure is shown in plain words.
 */

const TOKEN = 'hostinger-secret-token-c3'
const DOMAIN = 'hub.example.org'

test.describe.configure({ mode: 'serial' })

test('automatic certificate: fields, write-only token, plain result and phone layout', async ({
  page,
}) => {
  await page.goto('/settings')
  await expect(page.getByRole('heading', { name: 'HTTPS' })).toBeVisible()

  await page.getByRole('radio', { name: "Automatic certificate (Let's Encrypt)" }).check()

  // The fields appear, with DNS at Hostinger as the default challenge.
  await expect(page.locator('#acme-domain')).toBeVisible()
  await expect(page.locator('#acme-email')).toBeVisible()
  await expect(page.locator('#acme-challenge')).toHaveValue('dns-01')
  await expect(page.locator('#acme-token')).toBeVisible()
  await expect(page.getByTestId('acme-staging')).toBeChecked()

  await page.locator('#acme-domain').fill(DOMAIN)
  await page.locator('#acme-email').fill('clerk@example.org')
  await page.locator('#acme-token').fill(TOKEN)
  // The zone is filled from the address.
  await expect(page.locator('#acme-zone')).toHaveValue('example.org')

  await page.getByTestId('acme-save').click()
  await expect(page.getByTestId('acme-note')).toContainText('Saved')

  // The token field is empty after saving, and says one is saved.
  await expect(page.locator('#acme-token')).toHaveValue('')
  await expect(page.getByTestId('acme-token-saved')).toHaveText('Saved')

  // The API reports that a token is set, but never returns the token itself.
  const response = await page.request.get('/admin/https/acme/settings')
  expect(response.ok()).toBe(true)
  const text = await response.text()
  expect(text).not.toContain(TOKEN)
  expect(JSON.parse(text).dns_token_set).toBe(true)

  // "Get certificate now" shows the result in plain words. The route is
  // mocked: no test ever calls Let's Encrypt.
  await page.route('**/admin/https/acme/issue', (route) =>
    route.fulfill({
      status: 400,
      contentType: 'application/json',
      body: JSON.stringify({
        error:
          'The certificate could not be issued: the test server could not be reached.',
      }),
    }),
  )
  await page.getByTestId('acme-issue').click()
  await expect(page.getByTestId('acme-error')).toContainText(
    'TownCompute could not get a certificate yet.',
  )
  await expect(page.getByTestId('acme-error')).toContainText(
    'the test server could not be reached',
  )

  // A phone: every button in the Automatic form is full size, and nothing
  // scrolls sideways.
  await page.setViewportSize({ width: 375, height: 812 })
  const save = page.getByTestId('acme-save')
  const issue = page.getByTestId('acme-issue')
  for (const button of [save, issue]) {
    const box = await button.boundingBox()
    expect(box).not.toBeNull()
    expect(box!.width).toBeGreaterThan(280)
  }
  const sideways = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  )
  expect(sideways).toBeLessThanOrEqual(1)

  // Leave the shared test database as it was.
  await page.request.put('/admin/setup/tls', { data: { mode: 'none' } })
})

test('wizard HTTPS step offers the automatic choice and its fields', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/setup')

  const heading = page.locator('#wizard-heading')
  await expect(heading).toBeVisible()
  if ((await heading.textContent())?.trim() === 'Address') {
    await page.locator('#wizard-host').fill('127.0.0.1')
    await page.getByRole('button', { name: 'Continue' }).click()
  }
  await expect(heading).toHaveText('HTTPS')

  await page
    .getByRole('radio', { name: "Automatic certificate (Let's Encrypt)" })
    .check()
  await expect(page.locator('#acme-domain')).toBeVisible()
  await expect(page.locator('#acme-email')).toBeVisible()
  await expect(page.locator('#acme-token')).toBeVisible()
  await expect(page.locator('#acme-zone')).toBeVisible()
  await expect(page.getByTestId('acme-staging')).toBeChecked()
  await expect(
    page.getByRole('button', { name: 'Get certificate now' }),
  ).toBeVisible()
})
