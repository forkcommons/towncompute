import { expect, test } from '@playwright/test'
import { screenshot } from './helpers'

const INVITEE = {
  email: 'ux-test-staff@example.test',
  name: 'Sam Staff',
  password: 'ux-staff-password-123',
}

test('invite_and_accept: an admin invites staff, they accept once, then are listed', async ({
  page,
  browser,
}) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/staff')
  await expect(page.getByRole('heading', { name: 'Staff' })).toBeVisible()
  await expect(page.getByTestId('staff-table')).toBeVisible()

  // Admin makes a one-time invite link.
  await page.getByRole('button', { name: 'Invite staff' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Invite a staff member' }),
  ).toBeVisible()
  await page.locator('#invite-email').fill(INVITEE.email)
  await page.locator('#invite-role').selectOption('staff')
  await screenshot(page, 'invite-dialog', 1440, 900)
  await screenshot(page, 'invite-dialog', 1024, 768)
  await page.getByRole('button', { name: 'Make invite link' }).click()

  const linkInput = page.getByTestId('invite-link').locator('input')
  await expect(linkInput).toBeVisible()
  await expect(page.getByRole('button', { name: 'Copy' })).toBeVisible()
  const inviteUrl = await linkInput.inputValue()
  expect(inviteUrl).toMatch(/\/accept-invite\/[A-Za-z0-9_-]+$/)
  await page.getByRole('button', { name: 'Done' }).click()

  // The invitee accepts in a clean browser context (no admin session).
  const inviteeContext = await browser.newContext()
  const inviteePage = await inviteeContext.newPage()
  const inviteeErrors: string[] = []
  inviteePage.on('console', (message) => {
    if (message.type() === 'error') inviteeErrors.push(message.text())
  })
  inviteePage.on('pageerror', (error) => inviteeErrors.push(error.message))

  await inviteePage.goto(inviteUrl)
  await expect(
    inviteePage.getByRole('heading', { name: /Join your organization/ }),
  ).toBeVisible()
  await inviteePage.locator('#invite-name').fill(INVITEE.name)
  await inviteePage.locator('#invite-password').fill(INVITEE.password)
  await inviteePage.locator('#invite-confirm').fill(INVITEE.password)
  await inviteePage.getByRole('button', { name: 'Create my account' }).click()
  await expect(inviteePage).toHaveURL(/\/activity$/)
  await expect(
    inviteePage.getByRole('heading', { name: 'Activity' }),
  ).toBeVisible()
  await inviteeContext.close()

  // The member now appears in the staff list.
  await page.reload()
  const row = page
    .getByTestId('staff-table')
    .locator('tbody tr')
    .filter({ hasText: INVITEE.email })
  await expect(row).toContainText(INVITEE.name)
  await expect(row).toContainText('Staff')

  // Reset password makes another one-time link.
  await row.getByRole('button', { name: 'Reset password' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Password reset link' }),
  ).toBeVisible()
  const resetUrl = await page
    .getByTestId('invite-link')
    .locator('input')
    .inputValue()
  expect(resetUrl).toMatch(/\/accept-invite\//)
  await page.getByRole('button', { name: 'Done' }).click()

  // An invite link works only once.
  const reuseContext = await browser.newContext()
  const reusePage = await reuseContext.newPage()
  await reusePage.goto(inviteUrl)
  await reusePage.locator('#invite-name').fill('Someone Else')
  await reusePage.locator('#invite-password').fill('another-password-123')
  await reusePage.locator('#invite-confirm').fill('another-password-123')
  await reusePage.getByRole('button', { name: 'Create my account' }).click()
  await expect(reusePage.locator('.form-error')).toContainText(
    'invalid or has expired',
  )
  await reuseContext.close()

  // Clean up the test staff row.
  await page.reload()
  const liveRow = page
    .getByTestId('staff-table')
    .locator('tbody tr')
    .filter({ hasText: INVITEE.email })
  await liveRow.getByRole('button', { name: 'Remove' }).click()
  await expect(
    page.getByRole('dialog', { name: 'Remove this staff member?' }),
  ).toBeVisible()
  await page.getByRole('button', { name: 'Remove staff member' }).click()
  await expect(
    page.getByTestId('staff-table').locator('tbody tr').filter({ hasText: INVITEE.email }),
  ).toHaveCount(0)

  expect(consoleErrors).toEqual([])
  expect(inviteeErrors).toEqual([])
})
