import { expect, test } from '@playwright/test'
import { acceptNotice, freshStaff } from './helpers'

// Plan step 10: a guest invite works end to end.
// Invite -> open /guest/<code> -> redeem -> land in chat -> listed Active.
test('guest_invite_redeems_end_to_end', async ({ page, browser }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  // Guest invites are one per person per 30 days, so this test invites from a
  // fresh staff account rather than the shared admin.
  const inviter = await freshStaff(browser, page, 'guest-inviter')
  const staffPage = inviter.page

  await staffPage.goto('/guests')
  await expect(
    staffPage.getByRole('heading', { name: 'Guest invites' }),
  ).toBeVisible()
  await expect(staffPage.getByTestId('guest-rule')).toContainText(
    'One invite per person every 30 days',
  )
  await expect(staffPage.getByTestId('guest-rule')).toContainText('$2.00')
  await expect(staffPage.getByTestId('guest-rule')).toContainText('60 days')

  await staffPage.getByRole('button', { name: 'Make a guest invite' }).click()
  const linkInput = staffPage.getByLabel('Guest invite link')
  await expect(linkInput).toBeVisible()
  const link = await linkInput.inputValue()
  expect(link).toContain('/guest/')
  const code = link.split('/guest/')[1]
  expect(code.length).toBeGreaterThan(20)

  // A fresh context has no staff session, like a visitor with the link.
  const guestContext = await browser.newContext()
  const guestPage = await guestContext.newPage()
  await guestPage.goto(`/guest/${code}`)
  await expect(
    guestPage.getByRole('heading', { name: /Join .* as a guest/ }),
  ).toBeVisible()

  const guestName = 'Guest Tester'
  const guestEmail = `guest-${Date.now()}@example.test`
  await guestPage.locator('#guest-name').fill(guestName)
  await guestPage.locator('#guest-email').fill(guestEmail)
  await guestPage.getByRole('button', { name: 'Start chatting' }).click()
  // Redeeming signs the guest in; they accept the notice, then chat.
  await acceptNotice(guestPage)
  await expect(guestPage.getByRole('heading', { name: 'Ask anything' })).toBeVisible()
  await guestContext.close()

  // The dashboard lists the redeemed guest as active with $0 of $2 used.
  await staffPage.reload()
  const row = staffPage
    .getByTestId('guests-table')
    .locator('tbody tr')
    .filter({ hasText: guestName })
  await expect(row).toBeVisible()
  await expect(row).toContainText('Active until')
  await expect(row).toContainText('$0.00 (0 credits) of $2.00 (200 credits)')

  expect(consoleErrors).toEqual([])
})
