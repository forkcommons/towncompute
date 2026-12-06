import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'

const SCREENS = [
  { path: '/activity', title: 'Activity' },
  { path: '/machines', title: 'Your computers' },
  { path: '/status', title: 'System status' },
  { path: '/people', title: 'People' },
  { path: '/guests', title: 'Guest invites' },
  { path: '/allowance', title: 'Monthly allowance' },
  { path: '/providers', title: 'Backup AI services' },
  { path: '/staff', title: 'Staff' },
  { path: '/settings', title: 'Settings' },
]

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

test('every_screen_loads: no console errors and no serious axe violations', async ({
  page,
}) => {
  const consoleErrors: string[] = []
  const pageErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => pageErrors.push(error.message))

  for (const screen of SCREENS) {
    await page.goto(screen.path)
    await expect(page.getByRole('heading', { name: screen.title })).toBeVisible()
    expect(
      await seriousViolations(page),
      `accessibility on ${screen.path}`,
    ).toEqual([])
  }

  // The provider panel and the staff invite drawer are screens too.
  await page.goto('/providers')
  await page.getByRole('button', { name: 'Add a backup service' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Add a backup service' }),
  ).toBeVisible()
  expect(await seriousViolations(page), 'accessibility on provider panel').toEqual(
    [],
  )
  await page.getByRole('button', { name: 'Close' }).click()

  await page.goto('/staff')
  await page.getByRole('button', { name: 'Invite staff' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Invite a staff member' }),
  ).toBeVisible()
  expect(await seriousViolations(page), 'accessibility on invite drawer').toEqual(
    [],
  )
  await page.getByRole('button', { name: 'Close' }).click()

  expect(consoleErrors).toEqual([])
  expect(pageErrors).toEqual([])
})

test('every_screen_loads: the sign-in page is accessible', async ({ browser }) => {
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto('/signin')
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible()
  expect(await seriousViolations(page), 'accessibility on sign-in').toEqual([])
  await expect(
    page.getByText('Sign in to ask questions.'),
  ).toBeVisible()
  await expect(
    page.getByText(/Ask a staff member of your organization to reset your/),
  ).toBeVisible()
  await context.close()
})
