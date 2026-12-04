import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'

const SCREENS = 'C:/dev/phase-logs/r3a/screens'
const REAL = process.env.TC_REAL_LUCID === '1'

/**
 * Real-LUCID check (GET only, plus one "Use for members" click, which only
 * writes our database). Run with TC_REAL_LUCID=1 and the service pointed at the
 * real control token file and LUCID on 11435. Download is never clicked here;
 * the stub tests cover it.
 */
test('machines_page_real_lucid', async ({ page }) => {
  test.skip(!REAL, 'set TC_REAL_LUCID=1 to run against the real AI service')
  test.setTimeout(120_000)

  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/machines')
  await expect(
    page.getByRole('heading', { name: 'Your machines' }),
  ).toBeVisible()
  await expect(page.getByRole('heading', { name: 'Halo' })).toBeVisible()
  await expect(page.getByText('AMD Radeon(TM) 8060S Graphics')).toBeVisible()
  await expect(
    page.getByTestId('models-on-device').getByText('phi4-mini').first(),
  ).toBeVisible()
  await expect(page.getByText(/Other computers in your circle: \d+/)).toBeVisible()

  const violations = (await new AxeBuilder({ page }).analyze()).violations.filter(
    (violation) =>
      violation.impact === 'serious' || violation.impact === 'critical',
  )
  expect(
    violations.map((violation) => ({
      id: violation.id,
      nodes: violation.nodes.map((node) => node.target.join(' ')),
    })),
    'accessibility on Your machines',
  ).toEqual([])

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/machines-1440.png` })
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/machines-360.png`, fullPage: true })
  await page.setViewportSize({ width: 1440, height: 900 })

  // One click is allowed: it only writes our database.
  await page
    .getByTestId('models-on-device')
    .getByRole('button', { name: 'Use for members' })
    .first()
    .click()
  await expect(page.getByRole('status')).toContainText(
    'is now the AI model members use',
  )

  expect(consoleErrors).toEqual([])
})
