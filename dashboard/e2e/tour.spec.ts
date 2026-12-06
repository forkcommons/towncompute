import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const TOUR_KEY_PREFIX = 'tc_tour_seen:'

/** Forget that this staff member has seen the tour. */
async function forgetTour(page: Page): Promise<void> {
  await page.evaluate((prefix) => {
    for (const key of Object.keys(window.localStorage)) {
      if (key.startsWith(prefix)) window.localStorage.removeItem(key)
    }
  }, TOUR_KEY_PREFIX)
}

async function seriousViolations(page: Page) {
  const results = await new AxeBuilder({ page }).analyze()
  return results.violations
    .filter(
      (violation) =>
        violation.impact === 'serious' || violation.impact === 'critical',
    )
    .map((violation) => ({
      id: violation.id,
      impact: violation.impact,
      nodes: violation.nodes.map((node) => node.target.join(' ')),
    }))
}

test('tour: shows once on the first staff visit and Skip dismisses it', async ({
  page,
}) => {
  await page.goto('/activity')
  await forgetTour(page)
  await page.reload()

  const dialog = page.getByRole('dialog', { name: 'Activity' })
  await expect(dialog).toBeVisible()
  await expect(dialog).toBeFocused()

  await page.getByRole('button', { name: 'Skip' }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)

  // Seen now: a reload does not bring it back by itself.
  await page.reload()
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

test('tour: Next and Back walk every stop, and Done closes it', async ({
  page,
}) => {
  await page.goto('/activity')
  await forgetTour(page)
  await page.reload()

  const dialog = page.getByRole('dialog')
  await expect(dialog.getByRole('heading', { name: 'Activity' })).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Back' })).toBeDisabled()

  const stops = [
    'People',
    'Monthly allowance',
    'Your computers',
    'Backup AI services',
    'System status',
  ]
  for (const title of stops) {
    await dialog.getByRole('button', { name: 'Next' }).click()
    await expect(dialog.getByRole('heading', { name: title })).toBeVisible()
  }

  await dialog.getByRole('button', { name: 'Back' }).click()
  await expect(
    dialog.getByRole('heading', { name: 'Backup AI services' }),
  ).toBeVisible()

  await dialog.getByRole('button', { name: 'Next' }).click()
  await expect(dialog.getByRole('button', { name: 'Done' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Done' }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

test('tour: "Take the tour" starts it again and Escape closes it', async ({
  page,
}) => {
  await page.goto('/activity')
  await forgetTour(page)
  await page.reload()
  await expect(page.getByRole('dialog')).toBeVisible()
  await page.getByRole('button', { name: 'Skip' }).click()
  await expect(page.getByRole('dialog')).toHaveCount(0)

  await page.getByRole('button', { name: 'Take the tour' }).click()
  await expect(page.getByRole('dialog')).toBeVisible()

  await page.keyboard.press('Escape')
  await expect(page.getByRole('dialog')).toHaveCount(0)
})

test('tour: the open tour has no serious accessibility violations', async ({
  page,
}) => {
  await page.goto('/activity')
  await forgetTour(page)
  await page.reload()
  await expect(page.getByRole('dialog')).toBeVisible()
  expect(await seriousViolations(page), 'accessibility on tour step 1').toEqual(
    [],
  )

  await page.getByRole('button', { name: 'Next' }).click()
  expect(await seriousViolations(page), 'accessibility on tour step 2').toEqual(
    [],
  )
})
