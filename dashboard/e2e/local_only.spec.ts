import { expect, test } from '@playwright/test'

// Plan step 11: the admin can switch the organization to local-only mode.
// Turning it on turns backup providers off; the switch is admin-only and
// read-only when the server pins it on.
test('local_only_mode_switch: on turns backup providers off, off restores them', async ({
  page,
}) => {
  await page.goto('/allowance')
  await expect(
    page.getByRole('heading', { name: 'Monthly allowance' }),
  ).toBeVisible()

  const toggle = page.locator('#org-local-only')
  await expect(toggle).toBeVisible()
  await expect(toggle).not.toBeChecked()
  await expect(
    page.getByText('Chats never leave this machine. Backup providers are turned off.'),
  ).toBeVisible()

  await toggle.check()
  await page.getByRole('button', { name: 'Save settings' }).click()
  await expect(page.getByTestId('org-settings-status')).toHaveText('Saved.')

  // The backup provider page says the mode is off and cannot add providers.
  await page.goto('/providers')
  await expect(page.getByTestId('local-only-banner')).toContainText(
    'Off: local-only mode',
  )
  await expect(page.getByRole('button', { name: 'Add a backup service' })).toBeDisabled()

  // Turn it back off so later specs see a normal organization.
  await page.goto('/allowance')
  await page.locator('#org-local-only').uncheck()
  await page.getByRole('button', { name: 'Save settings' }).click()
  await expect(page.getByTestId('org-settings-status')).toHaveText('Saved.')

  await page.goto('/providers')
  await expect(page.getByRole('button', { name: 'Add a backup service' })).toBeEnabled()
  await expect(page.getByTestId('local-only-banner')).toHaveCount(0)
})
