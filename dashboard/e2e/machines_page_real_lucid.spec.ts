import AxeBuilder from '@axe-core/playwright'
import { expect, test } from '@playwright/test'
import { screens } from './screens'

const SCREENS = screens('lucidint/screens')
const REAL = process.env.TC_REAL_LUCID === '1'

/**
 * MANUAL ONLY: no automatic run includes this check, because it needs a real
 * AI engine and names the models and graphics card of one test computer.
 *
 * The one read-only check against the real AI engine. It only sends GET
 * requests (through the service's read routes); every button here is never
 * clicked. Run with TC_REAL_LUCID=1 and the service pointed at the real
 * control token file and LUCID on 11435.
 */
test('machines_page_real_lucid (manual only: needs a real AI engine)', async ({ page }) => {
  test.skip(!REAL, 'set TC_REAL_LUCID=1 to run against the real AI service')
  test.setTimeout(120_000)

  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/machines')
  await expect(page.getByRole('heading', { name: 'Your computers' })).toBeVisible()

  // This computer's real data, as LUCID reports it. The real engine takes a
  // couple of seconds per read, so give the first load room.
  await expect(page.getByRole('heading', { name: 'Halo' })).toBeVisible({
    timeout: 30_000,
  })
  await expect(page.getByText('AMD Radeon(TM) 8060S Graphics')).toBeVisible()
  await expect(
    page.getByTestId('models-on-device').getByText('phi4-mini').first(),
  ).toBeVisible()

  // Every section of the full-control page loads.
  for (const heading of [
    'Sharing rules',
    'Computers on your network',
    'AI models',
    'Big models across computers',
    'AI engine',
  ]) {
    await expect(page.getByRole('heading', { name: heading })).toBeVisible()
  }

  for (const width of [1440, 360]) {
    await page.setViewportSize({ width, height: width === 360 ? 740 : 900 })
    const violations = (await new AxeBuilder({ page }).analyze()).violations.filter(
      (violation) =>
        violation.impact === 'serious' || violation.impact === 'critical',
    )
    expect(
      violations.map((violation) => ({
        id: violation.id,
        nodes: violation.nodes.map((node) => node.target.join(' ')),
      })),
      `accessibility on Your computers at ${width}`,
    ).toEqual([])
    await page.screenshot({
      path: `${SCREENS}/machines-real-${width}.png`,
      fullPage: true,
    })
  }

  expect(consoleErrors).toEqual([])
})
