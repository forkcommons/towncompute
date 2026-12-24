import { join } from 'node:path'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { browserRequestHeaders, freshStaff } from './helpers'
import { screens } from './screens'

const SCREENS = screens('lucidint/screens')
// A normal folder path on whatever platform the suite runs on.
const MODEL_FOLDER = join('e2e', 'models')
const REAL_LUCID = process.env.TC_REAL_LUCID === '1'

test.skip(REAL_LUCID, 'change flows run against the stub LUCID only')

function watchConsole(page: Page): string[] {
  const errors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') errors.push(message.text())
  })
  page.on('pageerror', (error) => errors.push(error.message))
  return errors
}

async function noSeriousAxe(page: Page, label: string) {
  const violations = (await new AxeBuilder({ page }).analyze()).violations.filter(
    (violation) => violation.impact === 'serious' || violation.impact === 'critical',
  )
  expect(
    violations.map((violation) => ({
      id: violation.id,
      nodes: violation.nodes.map((node) => node.target.join(' ')),
    })),
    `accessibility on ${label}`,
  ).toEqual([])
}

test('admin_pauses_sharing', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await expect(page.getByRole('heading', { name: 'Your computers' })).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Sharing rules' })).toBeVisible()

  const pause = page.getByTestId('pause-sharing')
  await expect(pause).not.toBeChecked()
  await pause.check()
  await expect(page.getByTestId('lucid-message')).toContainText(/saved|paused/i)

  // The switch stays on after the page reloads the new state.
  await page.getByRole('button', { name: 'Refresh' }).click()
  await expect(pause).toBeChecked()
  await expect(page.getByText('Paused: paused by staff').first()).toBeVisible()

  await page.screenshot({ path: `${SCREENS}/admin_pauses_sharing.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('admin_sets_allowed_models', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await expect(page.getByRole('heading', { name: 'Sharing rules' })).toBeVisible()

  const allowed = page.getByTestId('allowed-models')
  await expect(allowed).toBeVisible()
  await expect(allowed.getByText('phi4-mini')).toBeVisible()

  // Offering a model is the explicit consent LUCID asks for.
  await allowed.getByRole('checkbox', { name: /phi4-mini/ }).click()
  await expect(page.getByRole('dialog', { name: /Offer phi4-mini/ })).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(page.getByTestId('lucid-message')).toContainText(/now offered/i)

  // The choice stays after the page reloads it from LUCID.
  await page.getByRole('button', { name: 'Refresh' }).click()
  await expect(allowed.getByRole('checkbox', { name: /phi4-mini/ })).toBeChecked()

  await page.screenshot({ path: `${SCREENS}/admin_sets_allowed_models.png`, fullPage: true })

  // Put the stub back as the other tests expect it: nothing offered.
  await allowed.getByRole('checkbox', { name: /phi4-mini/ }).click()
  await expect(page.getByRole('dialog', { name: /Stop offering phi4-mini/ })).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(page.getByTestId('lucid-message')).toContainText(/no longer offered/i)
  await expect(allowed.getByRole('checkbox', { name: /phi4-mini/ })).not.toBeChecked()

  expect(errors).toEqual([])
})

test('admin_invites_a_computer', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await page.getByTestId('invite-computer').click()

  const code = page.getByTestId('invitation-code').locator('input')
  // One copyable code carries the invitation, the hub's address and the back token.
  await expect(code).toHaveValue(/^tcjoin1\./)
  await expect(page.getByTestId('invitation-code')).toContainText(/works for another|expired/)
  await page.screenshot({ path: `${SCREENS}/admin_invites_a_computer.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('admin_joins_with_a_code', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await page.getByTestId('join-code').fill('lucid://join/e2e-example-code')
  await page.getByTestId('join-circle').click()
  await expect(page.getByText(/Asked to join/)).toBeVisible()
  await page.screenshot({ path: `${SCREENS}/admin_joins_with_a_code.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('admin_adds_a_model_folder', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await page.getByTestId('folder-path').fill(MODEL_FOLDER)
  await page.getByTestId('add-folder').click()
  await expect(page.getByTestId('model-folders')).toContainText(MODEL_FOLDER)
  await page.screenshot({ path: `${SCREENS}/admin_adds_a_model_folder.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('admin_sees_the_pinned_starter_model', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  const starters = page.getByTestId('starter-models')
  await expect(starters).toContainText('IBM Granite 4.2 3B')
  await expect(starters).toContainText('Recommended')
  await expect(starters.getByRole('button', { name: 'Download' })).toBeVisible()
  expect(errors).toEqual([])
})

test('admin_offers_a_model', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  const row = page
    .getByTestId('models-on-device')
    .locator('li')
    .filter({ hasText: 'phi4-mini' })
  await row.getByRole('button', { name: 'Offer to your group' }).click()
  await expect(page.getByRole('dialog', { name: /Offer phi4-mini/ })).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(row.getByText('Offered to your group')).toBeVisible()
  await page.screenshot({ path: `${SCREENS}/admin_offers_a_model.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('admin_uses_a_model_from_ollama', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')

  // gemma4:12b sits in an Ollama folder. It is on this computer even though
  // LUCID has not imported it, so it is listed here rather than as a download.
  const onDevice = page.getByTestId('models-on-device')
  const row = onDevice.locator('li').filter({ hasText: 'gemma4:12b' })
  await expect(row).toBeVisible()
  await expect(row).toContainText('found in Ollama')
  await expect(
    page.getByTestId('models-to-download').getByText('gemma4:12b'),
  ).toHaveCount(0)
  await expect(row.getByRole('button', { name: 'Download' })).toHaveCount(0)

  await row.getByRole('button', { name: 'Use from Ollama' }).click()
  await expect(
    page.getByRole('dialog', { name: /Use gemma4:12b from Ollama/ }),
  ).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(page.getByTestId('lucid-message')).toContainText(
    /ready to use from Ollama/,
  )

  await page.screenshot({ path: `${SCREENS}/admin_uses_a_model_from_ollama.png`, fullPage: true })

  // Put the stub back as the other tests expect it: nothing offered.
  await page.request.post('/admin/lucid/provide', {
    data: { model_name: 'gemma4:12b', enable: false },
    headers: browserRequestHeaders(),
  })
  expect(errors).toEqual([])
})

test('admin_plans_a_split', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await expect(page.getByRole('heading', { name: 'Big models across computers' })).toBeVisible()
  // The split controls live under Advanced.
  await page.getByTestId('big-models').getByText('Advanced', { exact: true }).click()

  // This computer is chosen; add the other computer.
  const computers = page.getByTestId('plan-computers').locator('li')
  await expect(computers).toHaveCount(2)
  await computers.nth(1).locator('input[type=checkbox]').check()

  await page.getByTestId('plan-split').click()
  await expect(page.getByTestId('plan-result')).toContainText(/needs .* of memory/)

  // Run the plan behind a confirm.
  await page.getByTestId('run-input').fill('hello')
  await page.getByTestId('run-plan').click()
  await expect(page.getByRole('dialog', { name: /Run this plan/ })).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(page.getByTestId('lucid-message')).toContainText('Answer: hi')

  await page.screenshot({ path: `${SCREENS}/admin_plans_a_split.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('staff_cannot_change', async ({ page, browser }) => {
  const staff = await freshStaff(browser, page, 'lucidstaff')
  const errors = watchConsole(staff.page)
  await staff.page.goto('/machines')
  await expect(staff.page.getByRole('heading', { name: 'Your computers' })).toBeVisible()

  // Plain staff see the page but no change controls.
  await expect(staff.page.getByTestId('pause-sharing')).toBeDisabled()
  await expect(staff.page.getByTestId('invite-computer')).toHaveCount(0)
  await expect(staff.page.getByTestId('add-folder')).toHaveCount(0)
  await expect(staff.page.getByText('Only an admin can change these rules.')).toBeVisible()

  // The service refuses a direct change even if the page is bypassed.
  const response = await staff.page.request.post('/admin/lucid/settings', {
    data: { manual_pause: true },
    headers: browserRequestHeaders(),
  })
  expect(response.status()).toBe(403)

  await staff.page.screenshot({ path: `${SCREENS}/staff_cannot_change.png`, fullPage: true })
  expect(errors).toEqual([])
})

test('machines_page_accessibility', async ({ page }) => {
  const errors = watchConsole(page)
  await page.goto('/machines')
  await expect(page.getByRole('heading', { name: 'Your computers' })).toBeVisible()

  await page.setViewportSize({ width: 1440, height: 900 })
  await noSeriousAxe(page, 'Your computers at 1440')
  await page.screenshot({ path: `${SCREENS}/machines-full-1440.png`, fullPage: true })

  await page.setViewportSize({ width: 360, height: 740 })
  await noSeriousAxe(page, 'Your computers at 360')
  await page.screenshot({ path: `${SCREENS}/machines-full-360.png`, fullPage: true })

  expect(errors).toEqual([])
})

test('the_own_engine_has_its_name_and_only_its_controls', async ({ page }) => {
  const errors = watchConsole(page)
  // The stub is LUCID. Change only what the own engine says differently.
  let removed = ''
  await page.route('**/admin/lucid/overview', async (route) => {
    const response = await route.fetch()
    const body = await response.json()
    await route.fulfill({
      response,
      json: { ...body, engine: 'own', notice: 'The key of this computer was lost.' },
    })
  })
  await page.route('**/admin/lucid/peers/*', async (route) => {
    removed = `${route.request().method()} ${new URL(route.request().url()).pathname}`
    await route.fulfill({ json: { removed: true } })
  })
  await page.goto('/machines')

  await expect(page.getByTestId('engine-lucid')).toContainText('TownCompute engine')
  await expect(page.getByTestId('engine-notice')).toContainText('was lost')
  for (const hidden of ['big-models', 'join-code', 'serve-content', 'install-engine']) {
    await expect(page.getByTestId(hidden)).toHaveCount(0)
  }
  await expect(page.getByTestId('check-hardware')).toHaveCount(1)

  await expect(page.getByTestId('peer-list')).toContainText('helper 12D3KooW')
  await page.getByTestId('remove-computer').first().click()
  await expect(page.getByRole('dialog', { name: /Remove/ })).toBeVisible()
  await page.getByTestId('confirm-action').click()
  await expect(page.getByTestId('lucid-message')).toContainText('no longer in your group')
  expect(removed).toMatch(/^DELETE .*\/admin\/lucid\/peers\/12D3KooWTESTPEER$/)

  await noSeriousAxe(page, 'your computers with the own engine')
  await page.screenshot({ path: `${SCREENS}/own_engine.png`, fullPage: true })
  expect(errors).toEqual([])
})
