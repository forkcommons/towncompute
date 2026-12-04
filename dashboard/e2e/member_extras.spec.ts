import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'

const SCREENS = 'C:/dev/phase-logs/extras/screens'
const PASSWORD = 'member-extras-password-123'

test.describe.configure({ mode: 'serial' })
test.setTimeout(240_000)

function memberEmail(label: string): string {
  return `extras-${label}-${Date.now()}@example.test`
}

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

/** Staff make a member invite from People and return the link. */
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

async function acceptInvite(
  browser: Browser,
  link: string,
  name: string,
  locale?: string,
): Promise<Page> {
  const context = await browser.newContext(locale ? { locale } : {})
  const page = await context.newPage()
  await page.goto(link)
  await page.locator('#member-invite-name').fill(name)
  await page.locator('#member-invite-password').fill(PASSWORD)
  await page.locator('#member-invite-confirm').fill(PASSWORD)
  await page
    .getByRole('button', { name: /Create my account|Crear mi cuenta/ })
    .click()
  await expect(page).toHaveURL(/\/welcome$/)
  return page
}

async function ask(page: Page, text: string, send = 'Send') {
  await page.locator('#chat-input').fill(text)
  await page.getByRole('button', { name: send }).click()
  await expect(page.locator('.message-assistant .markdown').last()).toBeVisible({
    timeout: 150_000,
  })
}

test('member_accepts_notice_then_chats', async ({ page, browser }) => {
  const email = memberEmail('notice')
  const link = await inviteMember(page, email, 'Notice Member')
  const memberPage = await acceptInvite(browser, link, 'Notice Member')

  // The notice is shown before chat, in English by default.
  await expect(
    memberPage.getByRole('heading', { name: 'Before you start' }),
  ).toBeVisible()
  await expect(memberPage.getByText(/What we store/)).toBeVisible()
  await expect(memberPage.getByRole('button', { name: 'I agree' })).toBeVisible()
  await expect(memberPage.getByRole('button', { name: 'Sign out' })).toBeVisible()

  await memberPage.setViewportSize({ width: 1440, height: 900 })
  await memberPage.screenshot({ path: `${SCREENS}/welcome-en-1440.png` })
  expect(await seriousViolations(memberPage), 'accessibility on welcome').toEqual(
    [],
  )
  await memberPage.setViewportSize({ width: 360, height: 740 })
  await memberPage.screenshot({ path: `${SCREENS}/welcome-en-360.png` })
  expect(
    await seriousViolations(memberPage),
    'accessibility on welcome at 360',
  ).toEqual([])

  // Agreeing opens the chat page, and a real answer arrives.
  await memberPage.setViewportSize({ width: 1440, height: 900 })
  await memberPage.getByRole('button', { name: 'I agree' }).click()
  await expect(memberPage).toHaveURL(/\/chat$/)
  await expect(
    memberPage.getByRole('heading', { name: 'Ask anything' }),
  ).toBeVisible()
  await ask(memberPage, 'Say hello in two words.')
  await expect(
    memberPage.getByText(/this organization's computers/),
  ).toBeVisible()

  // The footer link shows the notice again at any time.
  await memberPage.getByRole('link', { name: 'Privacy and terms' }).click()
  await expect(
    memberPage.getByRole('heading', { name: 'Before you start' }),
  ).toBeVisible()
  await memberPage.context().close()
})

test('member_chat_in_spanish', async ({ page, browser }) => {
  const email = memberEmail('spanish')
  const link = await inviteMember(page, email, 'Spanish Member')

  // A browser set to Spanish gets Spanish from the first page.
  const spanish = await acceptInvite(
    browser,
    link,
    'Spanish Member',
    'es-ES',
  )
  await expect(
    spanish.getByRole('heading', { name: 'Antes de empezar' }),
  ).toBeVisible()
  await expect(spanish.getByText(/Qué guardamos/)).toBeVisible()
  await spanish.setViewportSize({ width: 1440, height: 900 })
  await spanish.screenshot({ path: `${SCREENS}/welcome-es-1440.png` })
  expect(await seriousViolations(spanish), 'accessibility on welcome ES').toEqual(
    [],
  )

  await spanish.getByRole('button', { name: 'Acepto' }).click()
  await expect(spanish).toHaveURL(/\/chat$/)
  await expect(
    spanish.getByRole('heading', { name: 'Pregunta lo que quieras' }),
  ).toBeVisible()
  await expect(
    spanish.getByRole('button', { name: 'Enviar' }),
  ).toBeVisible()
  await ask(spanish, 'Saluda en dos palabras.', 'Enviar')
  await spanish.screenshot({ path: `${SCREENS}/chat-es-1440.png` })
  expect(await seriousViolations(spanish), 'accessibility on chat ES').toEqual([])
  await spanish.setViewportSize({ width: 360, height: 740 })
  await spanish.screenshot({ path: `${SCREENS}/chat-es-360.png` })
  expect(
    await seriousViolations(spanish),
    'accessibility on chat ES at 360',
  ).toEqual([])

  // Signing out and back in stays in Spanish and does not ask again.
  await spanish.getByRole('button', { name: 'Cerrar sesión' }).click()
  await expect(spanish).toHaveURL(/\/signin$/)
  await expect(
    spanish.getByRole('heading', { name: 'Iniciar sesión' }),
  ).toBeVisible()
  await spanish.locator('#signin-email').fill(email)
  await spanish.locator('#signin-password').fill(PASSWORD)
  await spanish.getByRole('button', { name: 'Iniciar sesión' }).click()
  await expect(spanish).toHaveURL(/\/chat$/)
  await spanish.context().close()
})

test('staff_resends_and_cancels_invite', async ({ page, browser }) => {
  const email = memberEmail('resend')
  const link = await inviteMember(page, email, 'Resend Member')

  // The waiting section lists the invite above the table.
  await page.goto('/people')
  const waiting = page.getByTestId('waiting-table')
  await expect(waiting).toBeVisible()
  const row = waiting.locator('tbody tr').filter({ hasText: email })
  await expect(row).toBeVisible()
  await expect(row.locator('td').nth(4)).toHaveText('No')
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/people-waiting-1440.png` })

  // "Copy new link" makes a fresh token and shows the new link.
  await row.getByRole('button', { name: 'Copy new link' }).click()
  const newLink = await page
    .getByTestId('resent-invite-link')
    .locator('input')
    .inputValue()
  expect(newLink).not.toBe(link)
  await page.getByRole('button', { name: 'Done' }).click()

  // The old link no longer works.
  const oldContext = await browser.newContext()
  const oldPage = await oldContext.newPage()
  await oldPage.goto(link)
  await oldPage.locator('#member-invite-name').fill('Old Link')
  await oldPage.locator('#member-invite-password').fill(PASSWORD)
  await oldPage.locator('#member-invite-confirm').fill(PASSWORD)
  await oldPage.getByRole('button', { name: 'Create my account' }).click()
  await expect(oldPage.getByText(/invalid or has expired/)).toBeVisible()
  await oldContext.close()

  // The new link works and the waiting row leaves the list.
  const memberPage = await acceptInvite(browser, newLink, 'Resend Member')
  await memberPage.getByRole('button', { name: 'I agree' }).click()
  await expect(memberPage).toHaveURL(/\/chat$/)
  await memberPage.context().close()
  await page.reload()
  await expect(
    page.getByTestId('waiting-table').locator('tbody tr').filter({ hasText: email }),
  ).toHaveCount(0)

  // A second invite can be cancelled, and its link stops working.
  const cancelEmail = memberEmail('cancel')
  const cancelLink = await inviteMember(page, cancelEmail, 'Cancel Member')
  await page.goto('/people')
  const cancelRow = page
    .getByTestId('waiting-table')
    .locator('tbody tr')
    .filter({ hasText: cancelEmail })
  await expect(cancelRow).toBeVisible()
  await cancelRow.getByRole('button', { name: 'Cancel invite' }).click()
  await page
    .getByRole('dialog', { name: 'Cancel this invite?' })
    .getByRole('button', { name: 'Cancel invite' })
    .click()
  await expect(
    page.getByTestId('waiting-table').locator('tbody tr').filter({ hasText: cancelEmail }),
  ).toHaveCount(0)

  const cancelContext = await browser.newContext()
  const cancelPage = await cancelContext.newPage()
  await cancelPage.goto(cancelLink)
  await cancelPage.locator('#member-invite-name').fill('Cancelled Link')
  await cancelPage.locator('#member-invite-password').fill(PASSWORD)
  await cancelPage.locator('#member-invite-confirm').fill(PASSWORD)
  await cancelPage.getByRole('button', { name: 'Create my account' }).click()
  await expect(cancelPage.getByText(/invalid or has expired/)).toBeVisible()
  await cancelContext.close()

  // The notice editor lives on Settings.
  await page.goto('/settings')
  await expect(
    page.getByRole('heading', { name: 'Notice for members' }),
  ).toBeVisible()
  await expect(page.locator('#notice-en')).toBeVisible()
  await expect(page.locator('#notice-es')).toBeVisible()
  await page.screenshot({ path: `${SCREENS}/notice-editor-1440.png` })
})
