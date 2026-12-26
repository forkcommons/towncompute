// The lock on a member's or guest's saved chats, in a real browser. The
// service tests look for chat text in a database dump; this spec checks that a
// person gets through every case, and that the hub only ever holds sealed text.
import { createHash, randomBytes } from 'node:crypto'
import AxeBuilder from '@axe-core/playwright'
import { chromium, expect, test, type Browser, type Page } from '@playwright/test'
import {
  acceptNotice,
  browserRequestHeaders,
  freshStaff,
  passChatLock,
} from './helpers'
import { screens } from './screens'
import { runSql } from './ux_fixtures'

const SCREENS = screens('chat-lock/screens')
const PASSWORD = 'chat-lock-password-1'
const NEW_PASSWORD = 'chat-lock-password-2'
const DB_URL = process.env.TC_TEST_DATABASE_URL ?? ''
const SERVED_URL = process.env.TC_E2E_SERVED_URL ?? ''

test.setTimeout(120_000)

/** The whole warning is on the first phone screen, before any scrolling. */
async function expectWarningInView(page: Page): Promise<void> {
  await page.setViewportSize({ width: 360, height: 740 })
  await page.evaluate(() => window.scrollTo(0, 0))
  const box = await page.getByRole('alert').boundingBox()
  expect(box!.y).toBeGreaterThanOrEqual(0)
  expect(box!.y + box!.height).toBeLessThanOrEqual(740)
}

/** Accessibility, no sideways scrolling, and a screenshot, desktop and phone. */
async function checkScreen(page: Page, name: string): Promise<void> {
  for (const [width, height] of [
    [1440, 900],
    [360, 740],
  ]) {
    await page.setViewportSize({ width, height })
    await page.screenshot({ path: `${SCREENS}/${name}-${width}.png`, fullPage: true })
    const { violations } = await new AxeBuilder({ page }).analyze()
    expect(
      violations
        .filter((v) => v.impact === 'serious' || v.impact === 'critical')
        .map((v) => v.id),
      `accessibility on ${name} at ${width}`,
    ).toEqual([])
    const overflow = await page.evaluate(
      () => document.documentElement.scrollWidth - window.innerWidth,
    )
    expect(overflow, `${name} fits ${width}`).toBeLessThanOrEqual(0)
    // A dialog is a fixed layer, so it does not make the page scroll.
    const dialog = page.getByRole('dialog')
    if (await dialog.isVisible()) {
      const past = await dialog.evaluate((element) =>
        Math.max(
          ...[element, ...element.querySelectorAll('*')].map(
            (part) => part.getBoundingClientRect().right,
          ),
        ),
      )
      expect(past, `the dialog of ${name} fits ${width}`).toBeLessThanOrEqual(width)
    }
  }
  await page.setViewportSize({ width: 1440, height: 900 })
}

async function memberInvite(adminPage: Page, email: string): Promise<string> {
  const made = await adminPage.request.post('/admin/members/invite', {
    headers: browserRequestHeaders(),
    data: { email, display_name: 'Lock Member', email_invite: false },
  })
  expect(made.ok()).toBeTruthy()
  return ((await made.json()) as { token: string }).token
}

/** A new member at the welcome page. */
async function joinMember(
  browser: Browser,
  adminPage: Page,
  label: string,
  locale?: string,
): Promise<{ page: Page; email: string }> {
  const email = `lock-${label}-${Date.now()}@example.test`
  const token = await memberInvite(adminPage, email)
  const context = await browser.newContext(locale ? { locale } : {})
  const page = await context.newPage()
  await page.goto(`/accept-member-invite/${token}`)
  await fillInvite(page)
  return { page, email }
}

async function fillInvite(page: Page): Promise<void> {
  await page.locator('#member-invite-name').fill('Lock Member')
  await page.locator('#member-invite-password').fill(PASSWORD)
  await page.locator('#member-invite-confirm').fill(PASSWORD)
  await page
    .getByRole('button', { name: /Create my account|Crear mi cuenta/ })
    .click()
  await expect(page).toHaveURL(/\/welcome$/)
}

async function signIn(page: Page, email: string, password: string): Promise<void> {
  await page.goto('/signin')
  await page.locator('#signin-email').fill(email)
  await page.locator('#signin-password').fill(password)
  await page.getByRole('button', { name: /^(Sign in|Iniciar sesión)$/ }).click()
  await expect(page).toHaveURL(/\/chat$/)
}

async function ask(page: Page, question: string): Promise<void> {
  const answers = page.locator('.message-assistant .markdown')
  const before = await answers.count()
  await page.locator('#chat-input').fill(question)
  await page.getByRole('button', { name: /^(Send|Enviar)$/ }).click()
  await expect(answers).toHaveCount(before + 1, { timeout: 60_000 })
  // The composer is free again once the answer has been saved.
  await expect(page.getByRole('button', { name: /^(Send|Enviar)$/ })).toBeVisible()
}

/** Choose a new password through a real one-hour email link. */
async function resetPassword(
  page: Page,
  email: string,
  password: string,
): Promise<void> {
  const token = randomBytes(24).toString('hex')
  const hash = createHash('sha256').update(token).digest('hex')
  runSql(
    `INSERT INTO password_resets (person_id, token_hash, expires_at)
     SELECT id, '\\x${hash}', now() + interval '1 hour'
     FROM people WHERE lower(email) = '${email}'`,
    DB_URL,
  )
  await page.goto(`/reset-password/${token}`)
  await expect(page.locator('#reset-password')).toBeVisible()
  await expect(page.getByTestId('lock-warning')).toContainText(
    'Sin él se pierden para siempre',
  )
  await checkScreen(page, 'reset-password-es')
  await checkInEnglish(page, 'reset-password')
  await page.locator('#reset-password').fill(password)
  await page.locator('#reset-confirm').fill(password)
  await page.locator('form button[type="submit"]').click()
  await expect(page).toHaveURL(/\/signin$/)
}

/** The same screen in English, for a person who reads Spanish. */
async function checkInEnglish(page: Page, name: string): Promise<void> {
  await page.getByRole('button', { name: 'English' }).click()
  await expect(page.getByTestId('lock-warning')).toContainText(
    'Without it they are gone forever.',
  )
  await checkScreen(page, name)
  await page.getByRole('button', { name: 'Español' }).click()
}

/** Everything the hub returns about this person's chats, as it is stored. */
async function storedChats(page: Page): Promise<string> {
  const rows = (await (await page.request.get('/me/chats')).json()) as { id: string }[]
  const chats = await Promise.all(
    rows.map(async ({ id }) => (await page.request.get(`/me/chats/${id}`)).text()),
  )
  return JSON.stringify(rows) + chats.join('\n')
}

function localKeys(page: Page): Promise<string[]> {
  return page.evaluate(() =>
    Object.keys(localStorage).filter((name) => name.startsWith('tc_chat_key')),
  )
}

const chatItem = (page: Page, text: string) =>
  page.locator('.chat-list-item').filter({ hasText: text })

test('member_code_second_device_and_sign_out', async ({ page, browser }) => {
  const { page: member, email } = await joinMember(browser, page, 'first')
  await member.getByRole('button', { name: 'I agree' }).click()
  const shown = member.getByTestId('chat-backup-code')
  await expect(shown).toHaveText(/^([0-9A-Z]{4}-){6}[0-9A-Z]{4}$/)
  const warning = member.getByRole('alert')
  for (const line of [
    'Your saved chats are locked. Only your password or this backup code can open them.',
    'If you forget your password and do not have this code, your old chats are GONE FOREVER.',
    'No exceptions. Staff cannot get them back. Nobody can.',
    'We show this code only once. Write it down or print it. Keep it in a safe place.',
  ])
    await expect(warning).toContainText(line)
  await expect(
    member.getByRole('heading', { name: 'Save this backup code now' }),
  ).toBeVisible()
  await expectWarningInView(member)
  await checkScreen(member, 'backup-code')
  // Only the tick lets the person go on. Escape does nothing.
  const next = member.getByRole('button', { name: 'Continue' })
  await member.keyboard.press('Escape')
  await expect(shown).toBeVisible()
  await expect(next).toBeDisabled()
  await member
    .getByLabel(
      'I saved my backup code. I understand that without my password and this code, my old chats are gone forever.',
    )
    .check()
  await expect(next).toBeEnabled()
  await member.getByRole('checkbox').uncheck()
  await expect(next).toBeDisabled()
  await expect(member.getByRole('button', { name: 'Copy' })).toBeVisible()
  await member.evaluate(() => {
    window.print = () => document.body.setAttribute('data-printed', 'yes')
  })
  await member.getByRole('button', { name: 'Print' }).click()
  await expect(member.locator('body')).toHaveAttribute('data-printed', 'yes')
  // Nothing is stored before the person says the code is saved.
  const before = await (await member.request.get('/me/chat-key')).json()
  expect(before.public_key).toBeNull()

  await passChatLock(member)
  await expect(member.getByTestId('chat-lock-note')).toContainText(
    'locked with a key only you hold',
  )
  await ask(member, 'Where is the heronpond?')
  await ask(member, 'And the second heronpond?')
  await expect(chatItem(member, 'heronpond')).toBeVisible()
  const stored = await storedChats(member)
  expect(stored).toContain('"sealed":true')
  expect(stored).not.toMatch(/heronpond|console\.log|markdown you asked/)

  // Regenerate sends the earlier messages without the answer it replaces.
  const sent = member.waitForRequest(
    (request) => request.method() === 'POST' && request.url().endsWith('/messages'),
  )
  await member.getByRole('button', { name: 'Regenerate' }).last().click()
  const body = (await sent).postDataJSON() as { history: { role: string }[] }
  expect(body.history.map((m) => m.role)).toEqual(['user', 'assistant', 'user'])
  await expect(member.getByRole('button', { name: 'Send' })).toBeVisible()

  await member.reload()
  await chatItem(member, 'heronpond').click()
  await expect(member.locator('.message-user')).toHaveCount(2)
  await expect(member.locator('.message-assistant .markdown')).toHaveCount(2)

  // Another device: signing in with the password is enough.
  const other = await (await browser.newContext()).newPage()
  await signIn(other, email, PASSWORD)
  await chatItem(other, 'heronpond').click()
  await expect(other.locator('.message-user').first()).toContainText('heronpond')

  // Signed in but without the key: the page asks for the password once.
  await other.evaluate(() => localStorage.clear())
  await other.reload()
  await other.locator('#lock-password').fill('not the password')
  await other.getByRole('button', { name: 'Continue' }).click()
  await expect(other.getByRole('alert')).toHaveText('That password is not right.')
  await checkScreen(other, 'ask-password')
  await other.locator('#lock-password').fill(PASSWORD)
  await other.getByRole('button', { name: 'Continue' }).click()
  await expect(chatItem(other, 'heronpond')).toBeVisible()
  await other.context().close()

  expect(await localKeys(member)).toHaveLength(1)
  await member.getByRole('button', { name: 'Sign out' }).click()
  await expect(member).toHaveURL(/\/signin$/)
  expect(await localKeys(member)).toEqual([])
  await member.context().close()
})

test('old_plain_chats_are_locked_when_the_code_is_saved', async ({ page, browser }) => {
  const { page: member, email } = await joinMember(browser, page, 'old')
  // Chats from before the update, and a session that is already signed in: a
  // reload forgets the password, so the page asks for it.
  runSql(
    `WITH c AS (INSERT INTO chats (person_id, title)
       SELECT id, 'Old otterbridge' FROM people WHERE lower(email) = '${email}'
       RETURNING id)
     INSERT INTO chat_messages (chat_id, role, content)
       SELECT id, 'user', 'The old otterbridge question' FROM c`,
    DB_URL,
  )
  await member.reload()
  await member.getByRole('button', { name: 'I agree' }).click()
  await member.locator('#lock-password').fill(PASSWORD)
  await member.getByRole('button', { name: 'Continue' }).click()
  await expect(member.getByTestId('chat-backup-code')).toBeVisible()
  expect(await storedChats(member)).toContain('otterbridge')

  await passChatLock(member)
  await chatItem(member, 'Old otterbridge').click()
  await expect(member.locator('.message-user')).toContainText('old otterbridge question')
  expect(await storedChats(member)).not.toContain('otterbridge')
  await member.context().close()
})

test('reset_opens_with_the_code_or_starts_over', async ({ page, browser }) => {
  const { page: member, email } = await joinMember(browser, page, 'reset', 'es-ES')
  await member.getByRole('button', { name: 'Acepto' }).click()
  const shown = member.getByTestId('chat-backup-code')
  await expect(shown).toBeVisible()
  for (const line of [
    'Solo tu contraseña o este código de respaldo pueden abrirlos.',
    'tus chats anteriores se PIERDEN PARA SIEMPRE.',
    'Sin excepciones. El personal no puede recuperarlos. Nadie puede.',
    'Mostramos este código una sola vez.',
  ])
    await expect(member.getByRole('alert')).toContainText(line)
  await expectWarningInView(member)
  await checkScreen(member, 'backup-code-es')
  // Leaving before the tick stores nothing; the next visit has a new code.
  const unconfirmed = (await shown.innerText()).trim()
  await member.getByRole('checkbox').check()
  await member.reload()
  await member.locator('#lock-password').fill(PASSWORD)
  await member.getByRole('button', { name: 'Continuar' }).click()
  await expect(shown).toBeVisible()
  await expect(shown).not.toHaveText(unconfirmed)
  const code = await passChatLock(member)
  await ask(member, '¿Dónde está la garzablanca?')

  await resetPassword(member, email, NEW_PASSWORD)
  await signIn(member, email, NEW_PASSWORD)
  await expect(member.locator('#lock-code')).toBeVisible()
  await checkScreen(member, 'enter-code-es')
  await checkInEnglish(member, 'enter-code')
  const open = member.getByRole('button', { name: 'Abrir mis chats' })
  await expect(open).toBeDisabled()
  await expect(member.getByTestId('lock-warning')).toContainText(
    'Sin él se pierden para siempre',
  )
  for (const wrong of ['0000-0000-0000-0000-0000-0000-0000', unconfirmed]) {
    await member.locator('#lock-code').fill(wrong)
    await open.click()
    await expect(member.getByRole('alert')).toContainText('no abrió tus chats')
  }
  await member.locator('#lock-code').fill(code!.toLowerCase().replace(/-/g, ' '))
  await open.click()
  await expect(chatItem(member, 'garzablanca')).toBeVisible()

  // The new password opens the lock from now on.
  await member.getByRole('button', { name: 'Cerrar sesión' }).click()
  await signIn(member, email, NEW_PASSWORD)
  await expect(chatItem(member, 'garzablanca')).toBeVisible()

  // Reset again, this time without the code.
  await resetPassword(member, email, PASSWORD)
  await signIn(member, email, PASSWORD)
  await member.getByRole('button', { name: 'No tengo el código' }).click()
  const dialog = member.getByRole('dialog')
  // Two confirms: the first deletes nothing and offers no delete button.
  await expect(dialog.getByRole('button', { name: /^Borrar/ })).toHaveCount(0)
  await checkScreen(member, 'start-over-first-es')
  await dialog.getByRole('button', { name: 'Empezar de cero' }).click()
  await expect(dialog).toContainText(
    'Esto borra todos tus chats anteriores para siempre. Nadie puede recuperarlos.',
  )
  await checkScreen(member, 'start-over-es')
  await dialog.getByRole('button', { name: 'Cancelar' }).click()
  await member.getByRole('button', { name: 'English' }).click()
  await member.getByRole('button', { name: 'I do not have the code' }).click()
  await checkScreen(member, 'start-over-first')
  await dialog.getByRole('button', { name: 'Start over' }).click()
  await expect(dialog).toContainText(
    'This deletes all your old chats forever. Nobody can get them back.',
  )
  await expect(
    dialog.getByRole('button', { name: 'Delete all my old chats forever' }),
  ).toBeVisible()
  await checkScreen(member, 'start-over')
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await member.getByRole('button', { name: 'Español' }).click()
  await expect(member.locator('#lock-code')).toBeVisible()
  await member.getByRole('button', { name: 'No tengo el código' }).click()
  await dialog.getByRole('button', { name: 'Empezar de cero' }).click()
  await dialog.getByRole('button', { name: 'Borrar todos mis chats anteriores para siempre' }).click()
  await expect(member.getByTestId('chat-backup-code')).toBeVisible()
  const second = await passChatLock(member)
  expect(second).not.toBe(code)
  await expect(member.locator('.chat-list-item')).toHaveCount(0)
  await ask(member, 'Otra pregunta')
  await member.context().close()
})

test('a_code_from_the_slower_tab_is_called_void', async ({ page, browser }) => {
  const { page: first } = await joinMember(browser, page, 'tabs')
  await first.getByRole('button', { name: 'I agree' }).click()
  await expect(first.getByTestId('chat-backup-code')).toBeVisible()
  const second = await first.context().newPage()
  await second.goto('/chat')
  await second.locator('#lock-password').fill(PASSWORD)
  await second.getByRole('button', { name: 'Continue' }).click()
  await expect(second.getByTestId('chat-backup-code')).toBeVisible()
  await passChatLock(first)

  await second.getByRole('checkbox').check()
  await second.getByRole('button', { name: 'Continue' }).click()
  await expect(
    second.getByRole('heading', { name: 'This code does not work' }),
  ).toBeVisible()
  await checkScreen(second, 'void-code')
  await second.getByRole('button', { name: 'Continue' }).click()
  await ask(second, 'Does the second tab work?')
  await first.context().close()
})

test('a_changed_lock_stops_the_chat', async ({ page, browser }) => {
  const { page: member } = await joinMember(browser, page, 'changed')
  await acceptNotice(member)
  // The hub now answers with a key that is not this person's.
  await member.route('**/me/chat-key', async (route) => {
    const response = await route.fetch()
    const view = await response.json()
    await route.fulfill({
      response,
      json: { ...view, public_key: 'dh2I7IMEE5Gd/p1NHVbxfmU8jJlAgt9bE3uQoK5u33Q=' },
    })
  })
  await member.reload()
  await expect(
    member.getByRole('heading', { name: 'Something does not match' }),
  ).toBeVisible()
  await expect(member.locator('#chat-input')).toHaveCount(0)
  await checkScreen(member, 'mismatch')
  await member.context().close()
})

test('guest_is_warned_before_sign_out', async ({ page, browser }) => {
  const inviter = await freshStaff(browser, page, 'lock-guest')
  const made = await inviter.page.request.post('/admin/guests', {
    data: {},
    headers: browserRequestHeaders(),
  })
  const { code } = (await made.json()) as { code: string }
  await inviter.page.context().close()

  const guest = await (await browser.newContext()).newPage()
  await guest.goto(`/guest/${code}`)
  await guest.locator('#guest-name').fill('Lock Guest')
  await guest.locator('#guest-email').fill(`lock-guest-${Date.now()}@example.test`)
  await guest.getByRole('button', { name: 'Start chatting' }).click()
  // No password and no code for a guest: a warning comes before the chat.
  await guest.getByRole('button', { name: 'I agree' }).click()
  for (const line of [
    'You have no backup code.',
    'your chats are GONE FOREVER.',
    'No exceptions. Staff cannot get them back. Nobody can.',
  ])
    await expect(guest.getByRole('alert')).toContainText(line)
  await expectWarningInView(guest)
  await checkScreen(guest, 'guest-start')
  await guest.getByRole('button', { name: 'Español' }).click()
  await expect(guest.getByRole('alert')).toContainText('se PIERDEN PARA SIEMPRE')
  await checkScreen(guest, 'guest-start-es')
  await guest.getByRole('button', { name: 'English' }).click()
  expect(await passChatLock(guest)).toBeNull()
  await ask(guest, 'Where is the guestheron?')
  expect(await storedChats(guest)).not.toContain('guestheron')
  await guest.reload()
  await expect(chatItem(guest, 'guestheron')).toBeVisible()

  await guest.getByRole('button', { name: 'Sign out' }).click()
  const dialog = guest.getByRole('dialog')
  await expect(dialog).toContainText('they are GONE FOREVER')
  await checkScreen(guest, 'guest-sign-out')
  await dialog.getByRole('button', { name: 'Stay signed in' }).click()
  await expect(chatItem(guest, 'guestheron')).toBeVisible()
  await guest.getByRole('button', { name: 'Español' }).click()
  await guest.getByRole('button', { name: 'Cerrar sesión' }).click()
  await expect(dialog).toContainText('se PIERDEN PARA SIEMPRE')
  await checkScreen(guest, 'guest-sign-out-es')
  await dialog.getByRole('button', { name: 'Seguir con la sesión abierta' }).click()
  await guest.getByRole('button', { name: 'English' }).click()

  // The same browser without its key: only starting over is left.
  await guest.evaluate(() => localStorage.clear())
  await guest.reload()
  await expect(
    guest.getByRole('heading', { name: 'Your old chats cannot be opened' }),
  ).toBeVisible()
  await guest.getByRole('button', { name: 'Start over' }).click()
  await guest.getByRole('dialog').getByRole('button', { name: 'Start over' }).click()
  await guest.getByRole('button', { name: 'Delete all my old chats forever' }).click()
  await passChatLock(guest)
  await expect(guest.locator('#chat-input')).toBeVisible()
  await expect(guest.locator('.chat-list-item')).toHaveCount(0)

  await guest.getByRole('button', { name: 'Sign out' }).click()
  await guest.getByRole('dialog').getByRole('button', { name: 'Sign out' }).click()
  await expect(guest).toHaveURL(/\/signin$/)
  expect(await localKeys(guest)).toEqual([])
  await guest.context().close()
})

test('forgot_password_warns_about_the_backup_code', async ({ browser }) => {
  for (const [locale, open, text] of [
    ['en-US', 'Forgot your password?', 'Without it they are gone forever.'],
    ['es-ES', '¿Olvidaste tu contraseña?', 'Sin él se pierden para siempre.'],
  ]) {
    const context = await browser.newContext({ locale, storageState: undefined })
    const page = await context.newPage()
    await page.goto('/signin')
    await page.getByText(open).click()
    await expect(page.getByTestId('lock-warning')).toContainText(text)
    await checkScreen(page, `forgot-password-${locale.slice(0, 2)}`)
    await context.close()
  }
})

test('staff_chats_say_the_organization_can_read_them', async ({ page }) => {
  await page.goto('/chat')
  await expect(page.getByTestId('staff-chat-note')).toHaveText(
    'Your organization can read and export these chats.',
  )
  await expect(page.getByTestId('chat-lock-note')).toHaveCount(0)
  await checkScreen(page, 'staff-chat')
})

test('works_on_a_hub_without_https', async ({ page }) => {
  // A phone opens the hub at a plain http:// name on the network. The browser
  // then hides its own crypto and clipboard, and the hub's real page rules
  // (CSP) apply, because the service itself serves the page.
  const token = await memberInvite(page, `lock-http-${Date.now()}@example.test`)
  const url = new URL(SERVED_URL)
  const browser = await chromium.launch({
    args: [`--host-resolver-rules=MAP hub.test ${url.hostname}`],
  })
  try {
    const context = await browser.newContext({
      viewport: { width: 360, height: 740 },
      baseURL: `http://hub.test:${url.port}`,
    })
    const phone = await context.newPage()
    const problems: string[] = []
    phone.on('pageerror', (error) => problems.push(error.message))
    await phone.goto(`/accept-member-invite/${token}`)
    expect(
      await phone.evaluate(() => [
        window.isSecureContext,
        typeof crypto.subtle,
        typeof navigator.clipboard,
      ]),
    ).toEqual([false, 'undefined', 'undefined'])
    await fillInvite(phone)
    await phone.getByRole('button', { name: 'I agree' }).click()
    await expect(phone.getByTestId('chat-backup-code')).toBeVisible()
    // Copying works without the clipboard the browser hides here.
    await phone.getByRole('button', { name: 'Copy' }).click()
    await expect(phone.getByRole('button', { name: 'Copied' })).toBeVisible()
    await passChatLock(phone)
    await ask(phone, 'Where is the plainheron?')
    await phone.reload()
    await phone.getByRole('button', { name: 'Chats' }).click()
    await chatItem(phone, 'plainheron').click()
    await expect(phone.locator('.message-user')).toContainText('plainheron')
    expect(problems).toEqual([])
  } finally {
    await browser.close()
  }
})
