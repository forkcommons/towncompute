import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'
import { acceptNotice } from './helpers'
import { screens } from './screens'
import { runSql } from './ux_fixtures'

const SCREENS = screens('records/screens')
const PASSWORD = 'records-e2e-password-123'
// The suite serves the dashboard on its own origin; an invite link may carry
// the saved public address instead.
const TEST_ORIGIN = process.env.TC_E2E_DASHBOARD_URL ?? 'http://127.0.0.1:5176'

test.describe.configure({ mode: 'serial' })
test.setTimeout(240_000)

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

async function inviteMember(
  adminPage: Page,
  email: string,
  name: string,
): Promise<string> {
  await adminPage.goto('/people')
  await adminPage.getByRole('button', { name: 'Add a member' }).click()
  await adminPage.locator('#member-invite-email').fill(email)
  await adminPage.locator('#member-invite-name').fill(name)
  await adminPage.getByRole('button', { name: 'Make invite link' }).click()
  const link = await adminPage
    .getByTestId('member-invite-link')
    .locator('input')
    .inputValue()
  await adminPage.getByRole('button', { name: 'Done' }).click()
  return link
}

/** Accept a member invite, accept the notice and ask one question. */
async function memberWithOneChat(
  browser: Browser,
  link: string,
  name: string,
): Promise<Page> {
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto(link.replace(/^https?:\/\/[^/]+/, TEST_ORIGIN))
  await page.locator('#member-invite-name').fill(name)
  await page.locator('#member-invite-password').fill(PASSWORD)
  await page.locator('#member-invite-confirm').fill(PASSWORD)
  await page.getByRole('button', { name: 'Create my account' }).click()
  await acceptNotice(page)
  await page.locator('#chat-input').fill('Say hello in two words.')
  await page.getByRole('button', { name: 'Send' }).click()
  await expect(
    page.locator('.message-assistant .markdown').last(),
  ).toBeVisible({ timeout: 150_000 })
  return page
}

async function openPersonAction(page: Page, name: string, action: string) {
  const row = page
    .getByTestId('people-table')
    .getByRole('row', { name: new RegExp(name) })
  await row.getByText('Actions', { exact: true }).click()
  await row.getByRole('button', { name: action }).click()
}

test('admin_sets_retention', async ({ page }) => {
  await page.goto('/settings')
  await expect(page.getByRole('heading', { name: 'Records' })).toBeVisible()
  await expect(page.getByTestId('records-summary')).toContainText(
    'kept until a person deletes them',
  )

  await expect(page.getByTestId('records-locked')).toContainText(
    'staff cannot read or export them',
  )

  await page.locator('#records-days').fill('30')
  await expect(page.getByTestId('records-summary')).toContainText(
    'after 30 days with no new question',
  )

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/records-settings-1440.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the Records section',
  ).toEqual([])
  await page.setViewportSize({ width: 360, height: 740 })
  await page.getByTestId('records-summary').scrollIntoViewIfNeeded()
  await page.screenshot({ path: `${SCREENS}/records-settings-360.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the Records section at 360',
  ).toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })

  await page.getByRole('button', { name: 'Save records settings' }).click()
  await expect(page.getByTestId('records-note')).toContainText('Saved')

  await page.reload()
  await expect(page.locator('#records-days')).toHaveValue('30')
  await expect(page.getByTestId('records-summary')).toContainText(
    'after 30 days with no new question',
  )
})

test('admin_exports_a_person', async ({ page, browser }) => {
  const name = 'Export Person'
  const link = await inviteMember(
    page,
    `records-export-${Date.now()}@example.test`,
    name,
  )
  const member = await memberWithOneChat(browser, link, name)

  await page.goto('/people')
  await openPersonAction(page, name, 'Export records')
  const dialog = page.getByRole('dialog', { name: /Export records for/ })
  await expect(dialog).toBeVisible()
  await expect(dialog).toContainText('not the text')
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/records-export-dialog-1440.png` })
  expect(await seriousViolations(page), 'accessibility on the export dialog').toEqual(
    [],
  )
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/records-export-dialog-360.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the export dialog at 360',
  ).toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })

  await dialog.locator('#export-reason').fill('request PR-2026-77')
  const downloadPromise = page.waitForEvent('download')
  await dialog.getByRole('button', { name: 'Export records' }).click()
  const download = await downloadPromise
  expect(download.suggestedFilename()).toMatch(/^records-.+\.zip$/)
  await expect(page.getByTestId('records-note')).toContainText('Exported the records')
  await member.context().close()
})

test('admin_deletes_on_request', async ({ page, browser }) => {
  const name = 'Delete Person'
  const link = await inviteMember(
    page,
    `records-delete-${Date.now()}@example.test`,
    name,
  )
  const member = await memberWithOneChat(browser, link, name)

  await page.goto('/people')
  await openPersonAction(page, name, 'Delete chat history')
  const dialog = page.getByRole('dialog', { name: /chat history for/ })
  await expect(dialog).toBeVisible()
  await dialog.locator('#delete-chats-reason').fill('request PR-2026-78')

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/records-delete-dialog-1440.png` })
  await dialog.getByRole('button', { name: 'Continue' }).click()
  // The second step says plainly that this cannot be undone.
  await expect(dialog).toContainText('cannot be undone')
  await page.screenshot({ path: `${SCREENS}/records-delete-confirm-1440.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the delete dialog',
  ).toEqual([])
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/records-delete-confirm-360.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the delete dialog at 360',
  ).toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })

  await dialog.getByRole('button', { name: 'Delete the chat history' }).click()
  await expect(page.getByTestId('records-note')).toContainText('Deleted 1 chat')
  await member.context().close()

  // The log has both lines, newest first, and can be filtered.
  await page.goto('/records')
  await expect(page.getByRole('heading', { name: 'Records log' })).toBeVisible()
  const table = page.getByTestId('records-log-table')
  await expect(table).toContainText('Deleted on request')
  await expect(table).toContainText('Export')
  await expect(table).toContainText('request PR-2026-78')

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/records-log-1440.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the records log',
  ).toEqual([])
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/records-log-360.png` })
  expect(
    await seriousViolations(page),
    'accessibility on the records log at 360',
  ).toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })

  await page.locator('#records-log-filter').selectOption('delete_on_request')
  await expect(table.locator('tbody tr')).toHaveCount(1)
  await expect(table).toContainText('Deleted on request')
  await expect(table).not.toContainText('request PR-2026-77')
})

test('admin_deletes_unlocked_chats_of_people_who_cannot_sign_in', async ({ page }) => {
  runSql(
    `WITH p AS (INSERT INTO people (display_name, email, role, status)
       VALUES ('Gone Person', 'gone-${Date.now()}@example.test', 'member', 'removed')
       RETURNING id),
     c AS (INSERT INTO chats (person_id, title) SELECT id, 'Old gone chat' FROM p
       RETURNING id)
     INSERT INTO chat_messages (chat_id, role, content)
       SELECT id, 'user', 'Old gone question' FROM c`,
    process.env.TC_TEST_DATABASE_URL ?? '',
  )
  await page.goto('/settings')
  await expect(page.getByTestId('records-gone')).toContainText(
    'who can no longer sign in',
  )
  await page.getByRole('button', { name: 'Delete these chats' }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('This cannot be undone.')
  await expect(dialog).toContainText('legal hold')
  for (const width of [1440, 360]) {
    await page.setViewportSize({ width, height: 900 })
    await page.screenshot({ path: `${SCREENS}/delete-unlocked-${width}.png` })
    expect(await seriousViolations(page)).toEqual([])
  }
  await page.setViewportSize({ width: 1440, height: 900 })
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(page.getByTestId('records-gone')).toBeVisible()
  await page.getByRole('button', { name: 'Delete these chats' }).click()
  await dialog.getByRole('button', { name: /^Delete \d+ chats? forever$/ }).click()
  await expect(page.getByText('It is in the records log.')).toBeVisible()
  await expect(page.getByTestId('records-gone')).toHaveCount(0)
  await page.goto('/records')
  await expect(page.getByRole('cell', { name: 'Unlocked chats deleted' }).first()).toBeVisible()
})
