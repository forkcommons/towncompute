import { expect, test } from '@playwright/test'
import { screenshot } from './helpers'

const SCREENS = [
  { path: '/activity', name: 'activity', title: 'Activity' },
  { path: '/people', name: 'people', title: 'People' },
  { path: '/guests', name: 'guests', title: 'Guest invites' },
  { path: '/allowance', name: 'allowance', title: 'Monthly allowance' },
  { path: '/providers', name: 'providers', title: 'Backup AI providers' },
  { path: '/staff', name: 'staff', title: 'Staff' },
  { path: '/settings', name: 'settings', title: 'Settings' },
]

test('screenshots: every screen at 1440 and 1024 wide', async ({ page, browser }) => {
  for (const screen of SCREENS) {
    await page.goto(screen.path)
    await expect(page.getByRole('heading', { name: screen.title })).toBeVisible()
    await screenshot(page, screen.name, 1440, 900)
    await screenshot(page, screen.name, 1024, 768)
  }

  await page.goto('/providers')
  await page.getByRole('button', { name: 'Add provider' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Add a backup provider' }),
  ).toBeVisible()
  await screenshot(page, 'provider-panel-add', 1440, 900)
  await screenshot(page, 'provider-panel-add', 1024, 768)
  await page.getByRole('button', { name: 'Close' }).click()

  await page.goto('/staff')
  await page.getByRole('button', { name: 'Invite staff' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Invite a staff member' }),
  ).toBeVisible()
  await screenshot(page, 'invite-dialog', 1440, 900)
  await screenshot(page, 'invite-dialog', 1024, 768)
  await page.getByRole('button', { name: 'Close' }).click()

  const context = await browser.newContext()
  const signInPage = await context.newPage()
  await signInPage.goto('/signin')
  await expect(
    signInPage.getByRole('heading', { name: 'Sign in' }),
  ).toBeVisible()
  await screenshot(signInPage, 'signin', 1440, 900)
  await screenshot(signInPage, 'signin', 1024, 768)
  await context.close()
})
