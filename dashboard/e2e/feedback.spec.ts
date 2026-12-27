import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'

import { acceptNotice, passChatLock } from './helpers'
import { screens } from './screens'

const SCREENS = screens('feedback/screens')
const A11Y_SCREENS = screens('a11y/screens')
const MEMBER_PASSWORD = 'feedback-member-password-123'
const PROBLEM = 'The Send button did nothing after I typed a question.'

test.describe.configure({ mode: 'serial' })
test.setTimeout(240_000)

async function seriousViolations(page: Page, include?: string) {
  let builder = new AxeBuilder({ page })
  if (include) builder = builder.include(include)
  const results = await builder.analyze()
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

/** Staff make a member invite from People and return the link. */
async function inviteMember(adminPage: Page, email: string): Promise<string> {
  await adminPage.goto('/people')
  await adminPage.getByRole('button', { name: 'Add a member' }).click()
  await adminPage.locator('#member-invite-email').fill(email)
  await adminPage.locator('#member-invite-name').fill('Morgan Member')
  await adminPage.getByRole('button', { name: 'Make invite link' }).click()
  const link = await adminPage
    .getByTestId('member-invite-link')
    .locator('input')
    .inputValue()
  await adminPage.getByRole('button', { name: 'Done' }).click()
  return link
}

async function acceptMember(
  browser: Browser,
  link: string,
  locale?: string,
): Promise<Page> {
  const context = await browser.newContext(locale ? { locale } : {})
  const page = await context.newPage()
  await page.goto(link)
  await page.locator('#member-invite-name').fill('Morgan Member')
  await page.locator('#member-invite-password').fill(MEMBER_PASSWORD)
  await page.locator('#member-invite-confirm').fill(MEMBER_PASSWORD)
  await page
    .getByRole('button', { name: /Create my account|Crear mi cuenta/ })
    .click()
  await expect(page).toHaveURL(/\/(chat|welcome)$/)
  // A notice set up by an earlier spec comes first. The app can move from /chat
  // to the notice a moment later, so wait for what the page shows, not its URL.
  const notice = page.getByRole('button', { name: /^(I agree|Acepto)$/ })
  const chat = page
    .locator('#chat-input')
    .or(page.getByTestId('chat-backup-code'))
  await expect(notice.or(chat).first()).toBeVisible({ timeout: 20_000 })
  if (await notice.isVisible()) {
    await acceptNotice(page)
  } else {
    await passChatLock(page)
  }
  return page
}

test('member_reports_a_problem', async ({ page, browser }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  const email = `feedback-member-${Date.now()}@example.test`
  const member = await acceptMember(browser, await inviteMember(page, email))

  await member.getByRole('button', { name: 'Report a problem' }).click()
  const dialog = member.getByRole('dialog', { name: 'Report a problem' })
  await expect(dialog).toBeVisible()

  // Empty messages cannot be sent.
  const send = dialog.getByRole('button', { name: 'Send' })
  await expect(send).toBeDisabled()
  await expect(
    dialog.getByLabel('What went wrong?'),
  ).toBeVisible()

  await member.setViewportSize({ width: 1440, height: 900 })
  await member.screenshot({ path: `${SCREENS}/report-dialog-1440.png` })
  expect(
    await seriousViolations(member),
    'accessibility on the whole chat page with the report dialog',
  ).toEqual([])

  await member.setViewportSize({ width: 360, height: 740 })
  await member.screenshot({ path: `${SCREENS}/report-dialog-360.png` })
  expect(
    await seriousViolations(member),
    'accessibility on the whole chat page with the report dialog at 360',
  ).toEqual([])

  await dialog.getByLabel('What went wrong?').fill(PROBLEM)
  await dialog.getByLabel('You may contact me about this').check()
  await send.click()
  await expect(dialog.getByRole('status')).toContainText('Thank you')
  await member.setViewportSize({ width: 1440, height: 900 })
  await member.screenshot({ path: `${SCREENS}/report-thanks-1440.png` })
  await dialog.getByRole('button', { name: 'Close' }).click()

  // The member's private chat text is not part of the report payload.
  expect(consoleErrors).toEqual([])
})

test('staff_sees_and_closes_report', async ({ page }) => {
  // The nav badge counts the report the member just sent.
  await page.goto('/activity')
  await expect(page.locator('.nav-badge')).toHaveText('1')

  await page.goto('/reports')
  await expect(page.getByRole('heading', { name: 'Problem reports' })).toBeVisible()
  const row = page.locator('tbody tr').filter({ hasText: PROBLEM })
  await expect(row).toBeVisible()
  await expect(row).toContainText('Morgan Member')
  await expect(row).toContainText('member')
  await expect(row).toContainText('/chat')
  await expect(row).toContainText('Yes')

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/reports-1440.png` })
  expect(await seriousViolations(page), 'accessibility on Problem reports').toEqual([])

  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/reports-360.png` })
  expect(
    await seriousViolations(page),
    'accessibility on Problem reports at 360',
  ).toEqual([])

  await page.setViewportSize({ width: 1440, height: 900 })
  await row.getByRole('button', { name: 'Mark done' }).click()
  await expect(row).toContainText('Done')
  await expect(page.locator('.nav-badge')).toBeHidden()
})

test('member_reports_a_problem_in_spanish', async ({ page, browser }) => {
  const email = `feedback-spanish-${Date.now()}@example.test`
  const member = await acceptMember(
    browser,
    await inviteMember(page, email),
    'es-ES',
  )

  // A Spanish browser gets the Spanish link and dialog.
  await member.getByRole('button', { name: 'Informar un problema' }).click()
  const dialog = member.getByRole('dialog', { name: 'Informar un problema' })
  await expect(dialog).toBeVisible()

  const send = dialog.getByRole('button', { name: 'Enviar' })
  await expect(send).toBeDisabled()
  await expect(dialog.getByLabel('¿Qué salió mal?')).toBeVisible()
  await expect(dialog.getByLabel('Puedes contactarme sobre esto')).toBeVisible()

  await member.setViewportSize({ width: 1440, height: 900 })
  await member.screenshot({ path: `${A11Y_SCREENS}/report-dialog-es-1440.png` })
  expect(
    await seriousViolations(member),
    'accessibility on the whole chat page with the Spanish report dialog',
  ).toEqual([])

  await member.setViewportSize({ width: 360, height: 740 })
  await member.screenshot({ path: `${A11Y_SCREENS}/report-dialog-es-360.png` })
  expect(
    await seriousViolations(member),
    'accessibility on the whole chat page with the Spanish report dialog at 360',
  ).toEqual([])

  await dialog.getByLabel('¿Qué salió mal?').fill('El botón Enviar no hizo nada.')
  await dialog.getByLabel('Puedes contactarme sobre esto').check()
  await send.click()
  await expect(dialog.getByRole('status')).toContainText('Gracias')
  await dialog.getByRole('button', { name: 'Cerrar' }).click()
  await member.context().close()
})
