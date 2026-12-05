import { expect, test } from '@playwright/test'

// Strata is the second engine for very large models. The settings screen says
// plainly when it is not running and lets an admin point at a Strata server
// they started themselves; TownCompute never starts one.
test('strata settings: save an address and see plain status', async ({ page }) => {
  await page.goto('/settings')
  await expect(page.getByRole('heading', { name: 'AI engines' })).toBeVisible()

  const section = page.getByTestId('strata-settings')
  const enabled = section.getByTestId('strata-enabled')
  const status = section.getByTestId('strata-status')

  // Nothing is running by default.
  await expect(status).toContainText('Not running')

  // Point at a closed loopback port: the service answers quickly that Strata
  // is not running, in plain words.
  await enabled.check()
  await section.getByTestId('strata-address').fill('http://127.0.0.1:1')
  await section.getByRole('button', { name: 'Save Strata settings' }).click()
  await expect(section.getByText('Strata settings saved.')).toBeVisible()
  await expect(status).toContainText('Not running')
  await expect(
    section.getByText('Start Strata on this computer, then press Check again.'),
  ).toBeVisible()

  // "Check again" asks the engine right now and still says it is down.
  await section.getByTestId('strata-check').click()
  await expect(status).toContainText('Not running')

  // The default address is a public address check the service refuses.
  await section.getByTestId('strata-address').fill('http://8.8.8.8:18191')
  await section.getByRole('button', { name: 'Save Strata settings' }).click()
  await expect(section.getByText(/must be this computer/)).toBeVisible()

  // Put the screen back the way other specs expect it.
  await enabled.uncheck()
  await section.getByTestId('strata-address').fill('http://127.0.0.1:18191')
  await section.getByRole('button', { name: 'Save Strata settings' }).click()
  await expect(section.getByText('Strata settings saved.')).toBeVisible()
})
