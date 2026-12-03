import { expect, test } from '@playwright/test'

// Plan step 10: a guest invite works end to end.
// Invite -> open /guest/<code> -> redeem -> listed Active in the dashboard.
test('guest_invite_redeems_end_to_end', async ({ page, browser }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/guests')
  await expect(
    page.getByRole('heading', { name: 'Guest invites' }),
  ).toBeVisible()
  await expect(page.getByTestId('guest-rule')).toContainText(
    'One invite per person every 30 days',
  )
  await expect(page.getByTestId('guest-rule')).toContainText('$2.00')
  await expect(page.getByTestId('guest-rule')).toContainText('60 days')

  await page.getByRole('button', { name: 'Make a guest invite' }).click()
  const linkInput = page.getByLabel('Guest invite link')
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
    guestPage.getByRole('heading', { name: 'Join this organization as a guest' }),
  ).toBeVisible()

  const guestName = 'Guest Tester'
  const guestEmail = `guest-${Date.now()}@example.test`
  await guestPage.locator('#guest-name').fill(guestName)
  await guestPage.locator('#guest-email').fill(guestEmail)
  await guestPage.getByRole('button', { name: 'Redeem invite' }).click()
  await expect(guestPage.getByTestId('guest-redeemed')).toContainText(
    'You can now use the chat page',
  )
  await guestContext.close()

  // The dashboard lists the redeemed guest as active with $0 of $2 used.
  await page.reload()
  const row = page
    .getByTestId('guests-table')
    .locator('tbody tr')
    .filter({ hasText: guestName })
  await expect(row).toBeVisible()
  await expect(row).toContainText('Active until')
  await expect(row).toContainText('$0.00 of $2.00')

  expect(consoleErrors).toEqual([])
})
