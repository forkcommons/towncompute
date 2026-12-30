import { createHmac } from 'node:crypto'
import { readFileSync } from 'node:fs'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'
import { acceptNotice, browserRequestHeaders, freshStaff } from './helpers'
import { screens } from './screens'

/**
 * The same behaviours as plain_pages, where they depend on what the real
 * service answers: nothing here is stubbed.
 */
const SHOTS = screens('plain')

function base32Decode(secret: string): Buffer {
  const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567'
  let bits = ''
  for (const character of secret.replace(/[^A-Z2-7]/gi, '').toUpperCase()) {
    const index = alphabet.indexOf(character)
    if (index < 0) continue
    bits += index.toString(2).padStart(5, '0')
  }
  const bytes: number[] = []
  for (let offset = 0; offset + 8 <= bits.length; offset += 8) {
    bytes.push(Number.parseInt(bits.slice(offset, offset + 8), 2))
  }
  return Buffer.from(bytes)
}

/** The six-digit code an authenticator app would show, optionally one step on. */
function totp(secret: string, offsetSteps = 0): string {
  const counter = Math.floor(Date.now() / 1000 / 30) + offsetSteps
  const message = Buffer.alloc(8)
  message.writeBigUInt64BE(BigInt(counter))
  const digest = createHmac('sha1', base32Decode(secret)).update(message).digest()
  const offset = digest[digest.length - 1] & 0x0f
  const value =
    (((digest[offset] & 0x7f) << 24) |
      (digest[offset + 1] << 16) |
      (digest[offset + 2] << 8) |
      digest[offset + 3]) %
    1_000_000
  return String(value).padStart(6, '0')
}

async function shot(page: Page, name: string) {
  for (const [width, height] of [
    [1440, 900],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height })
    await page.screenshot({ path: `${SHOTS}/real-${name}-${width}.png`, fullPage: true })
  }
  await page.setViewportSize({ width: 1440, height: 900 })
}

async function post(page: Page, path: string, data: unknown) {
  const response = await page.request.post(path, { data, headers: browserRequestHeaders() })
  expect(response.ok(), `${path}: ${response.status()} ${await response.text()}`).toBeTruthy()
  return response.json()
}

test('staff invite for a person with two-step sign-in asks for the code', async ({
  page,
  browser,
}) => {
  const staff = await freshStaff(browser, page, 'twostep')
  await staff.page.goto('/security')
  await staff.page.getByRole('button', { name: 'Turn on two-step sign-in' }).click()
  const secret = (await staff.page.getByTestId('two-step-secret').innerText()).replace(/\s+/g, '')
  await staff.page.locator('#two-step-confirm').fill(totp(secret))
  await staff.page.getByRole('button', { name: 'Turn on two-step sign-in' }).click()
  await expect(staff.page.getByTestId('recovery-codes')).toBeVisible()
  await staff.page.context().close()

  const invite = await post(page, '/admin/staff', { email: staff.email, role: 'staff' })
  const context = await browser.newContext()
  const joining = await context.newPage()
  await joining.goto(`${new URL(page.url()).origin}/accept-invite/${invite.token}`)
  await joining.locator('#invite-name').fill('E2E twostep')
  await joining.locator('#invite-password').fill('another-password-123')
  await joining.locator('#invite-confirm').fill('another-password-123')
  await joining.getByRole('button', { name: 'Create my account' }).click()
  await expect(joining.getByRole('heading', { name: 'Enter your sign-in code' })).toBeVisible()
  await shot(joining, 'staff-invite-two-step')
  await joining.locator('#signin-two-step').fill(totp(secret, 1))
  await joining.getByRole('button', { name: 'Continue' }).click()
  await expect(joining).toHaveURL(/\/(activity|setup)$/, { timeout: 30_000 })
  await context.close()

  // The same for a password reset: a new password does not skip the code.
  const people = await (await page.request.get('/admin/staff')).json()
  const id = people.find((person: { email: string }) => person.email === staff.email).id
  const reset = await post(page, `/admin/staff/${id}/reset`, {})
  const again = await browser.newContext()
  const resetting = await again.newPage()
  await resetting.goto(`${new URL(page.url()).origin}/accept-invite/${reset.token}`)
  await resetting.locator('#invite-name').fill('E2E twostep')
  await resetting.locator('#invite-password').fill('third-password-12345')
  await resetting.locator('#invite-confirm').fill('third-password-12345')
  await resetting.getByRole('button', { name: 'Create my account' }).click()
  await expect(
    resetting.getByRole('heading', { name: 'Enter your sign-in code' }),
  ).toBeVisible({ timeout: 30_000 })
  await again.close()
})

test('removing a staff member: the dialog, the records log and the People page', async ({
  page,
  browser,
}) => {
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  const staff = await freshStaff(browser, page, 'gone')
  await staff.page.context().close()
  await page.goto('/staff')
  const row = page.locator('tbody tr').filter({ hasText: staff.email })
  await row.getByRole('button', { name: 'Remove', exact: true }).click()
  await expect(page.getByRole('dialog')).toContainText('chats and usage records are kept')
  await expect(page.getByRole('dialog')).toContainText('nobody used yet stop working')
  await expect(page.getByRole('dialog')).toContainText('old chats do not come back')
  await page.getByRole('button', { name: 'Remove staff member' }).click()
  await expect(row).toHaveCount(0)

  await page.goto('/records')
  await expect(page.getByRole('cell', { name: 'Staff member removed' }).first()).toBeVisible()
  await shot(page, 'records-log')

  await page.goto('/people')
  await page.getByLabel('Show removed').check()
  const removed = page.locator('tbody tr').filter({ hasText: 'E2E gone' })
  await expect(removed).toContainText('Removed')
  await removed.locator('summary').click()
  // The hub refuses these for removed staff, so none may be offered.
  for (const name of ['Reset password', 'Restore', 'Remove', 'Pause']) {
    await expect(removed.getByRole('button', { name, exact: true })).toHaveCount(0)
  }
  await expect(removed.getByRole('button', { name: 'Export records' })).toBeVisible()
  await shot(page, 'people-removed-staff')
  const results = await new AxeBuilder({ page }).analyze()
  expect(results.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical')).toEqual([])
  expect(errors).toEqual([])
})

test('a removed member is not offered a password reset', async ({ page, browser }) => {
  const email = `e2e-removedmember-${Date.now()}@example.test`
  await page.goto('/people')
  const invite = await post(page, '/admin/members/invite', { email })
  const context = await browser.newContext()
  const member = await context.newPage()
  await member.goto(`${new URL(page.url()).origin}/accept-member-invite/${invite.token}`)
  await member.locator('#member-invite-name').fill('E2E removed member')
  await member.locator('#member-invite-password').fill('member-password-123')
  await member.locator('#member-invite-confirm').fill('member-password-123')
  await member.getByRole('button', { name: 'Create my account' }).click()
  await expect(member).toHaveURL(/\/(welcome|chat)$/, { timeout: 30_000 })
  await context.close()

  await page.reload()
  const row = page.locator('tbody tr').filter({ hasText: email })
  await row.locator('summary').click()
  await row.getByRole('button', { name: 'Reset password' }).click()
  await page.getByRole('button', { name: 'Make reset link' }).click()
  const link = await page.getByTestId('member-invite-link').locator('input').inputValue()
  await page.getByRole('dialog').getByRole('button', { name: 'Done' }).click()

  // The link itself: a new password that signs in, and the old one does not.
  const again = await browser.newContext()
  const reset = await again.newPage()
  await reset.goto(link.replace(/^https?:\/\/[^/]+/, new URL(page.url()).origin))
  await reset.locator('#member-invite-name').fill('E2E removed member')
  await reset.locator('#member-invite-password').fill('new-member-password-123')
  await reset.locator('#member-invite-confirm').fill('new-member-password-123')
  await reset.getByRole('button', { name: 'Create my account' }).click()
  await expect(reset).toHaveURL(/\/(welcome|chat)$/, { timeout: 30_000 })
  const signIn = (password: string) =>
    reset.request.post(`${new URL(page.url()).origin}/auth/login`, {
      data: { email, password },
      headers: browserRequestHeaders(),
    })
  expect((await signIn('member-password-123')).ok()).toBe(false)
  expect((await signIn('new-member-password-123')).ok()).toBe(true)
  await again.close()

  await page.reload()
  await row.locator('summary').click()
  await expect(row.getByRole('button', { name: 'Reset password' })).toBeVisible()
  await row.getByRole('button', { name: 'Remove', exact: true }).click()
  await page.getByRole('dialog').getByRole('button', { name: 'Remove', exact: true }).click()
  // Box empty: the removed row is gone from the list.
  await expect(page.getByLabel('Show removed')).not.toBeChecked()
  await expect(page.getByTestId('people-table').locator('tbody tr').first()).toBeVisible()
  await expect(row).toHaveCount(0)
  await page.getByLabel('Show removed').check()
  await expect(row).toContainText('Removed')
  await row.locator('summary').click()
  await expect(row.getByRole('button', { name: 'Reset password' })).toHaveCount(0)
})

const SHUT_OUT = {
  'en-US': 'This invite cannot be used because the account is paused. Ask your organization\u2019s staff.',
  'es-ES': 'No se puede usar esta invitación porque la cuenta está en pausa. Pregunta al personal de tu organización.',
}

async function fill(page: Page, prefix: string, password: string) {
  await page.locator(`#${prefix}-name`).fill('E2E shut out')
  await page.locator(`#${prefix}-password`).fill(password)
  await page.locator(`#${prefix}-confirm`).fill(password)
  await page.locator('button[type="submit"]').click()
}

test('an invite for a paused member is refused and says why', async ({
  page,
  browser,
}) => {
  const email = `e2e-shutout-${Date.now()}@example.test`
  await page.goto('/people')
  const origin = new URL(page.url()).origin
  const first = await post(page, '/admin/members/invite', { email })
  const context = await browser.newContext()
  const member = await context.newPage()
  await member.goto(`${origin}/accept-member-invite/${first.token}`)
  await fill(member, 'member-invite', 'member-password-123')
  await expect(member).toHaveURL(/\/(welcome|chat)$/, { timeout: 30_000 })
  await context.close()

  // A reset link made while the member was active, used after the pause.
  const link = await post(page, '/admin/members/invite', { email })
  const people = await (await page.request.get('/admin/people')).json()
  const id = people.find((person: { email: string }) => person.email === email).id

  const openLink = async (locale: 'en-US' | 'es-ES', name: string) => {
    const other = await browser.newContext({ locale })
    const visitor = await other.newPage()
    await visitor.goto(`${origin}/accept-member-invite/${link.token}`)
    // The link check still accepts the link: the refusal comes on using it.
    await fill(visitor, 'member-invite', 'member-password-456')
    await expect(visitor.getByRole('alert')).toContainText(SHUT_OUT[locale])
    await shot(visitor, name)
    await other.close()
  }

  await post(page, `/admin/people/${id}/suspend`, {})
  await openLink('en-US', 'member-invite-paused-en')
  await openLink('es-ES', 'member-invite-paused-es')

  await page.reload()
  await page.getByRole('button', { name: 'Add a member' }).click()
  await page.locator('#member-invite-email').fill(email)
  const dialog = page.getByRole('dialog')
  // Nothing will be reset, so nothing about a reset is warned.
  await expect(dialog).not.toContainText('resets the person')
  await page.getByRole('button', { name: 'Make invite link' }).click()
  await expect(dialog.getByRole('alert')).toContainText('This person is paused.')
  await shot(page, 'people-invite-paused')

})

/** A new person follows a member invite up to the empty chat page. */
async function join(browser: Browser, url: string, name: string) {
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto(url)
  await page.locator('#member-invite-name').fill(name)
  await page.locator('#member-invite-password').fill('member-password-123')
  await page.locator('#member-invite-confirm').fill('member-password-123')
  await page.getByRole('button', { name: 'Create my account' }).click()
  await acceptNotice(page)
  return { context, page }
}

async function ask(page: Page, question: string) {
  await page.locator('#chat-input').fill(question)
  await page.getByRole('button', { name: 'Send' }).click()
  await expect(page.locator('.message-assistant .markdown').last()).toBeVisible({ timeout: 30_000 })
}

async function chatsOf(page: Page): Promise<unknown[]> {
  const response = await page.request.get('/me/chats')
  expect(response.ok()).toBe(true)
  const body = await response.json()
  return Array.isArray(body) ? body : body.chats
}

test('a removed member is invited again and starts with a new, empty account', async ({
  page,
  browser,
}) => {
  const stamp = Date.now()
  const email = `e2e-return-${stamp}@example.test`
  const name = `E2E return ${stamp}`
  await page.goto('/people')
  const origin = new URL(page.url()).origin
  const inviteUrl = async () =>
    `${origin}/accept-member-invite/${(await post(page, '/admin/members/invite', { email })).token}`

  const old = await join(browser, await inviteUrl(), name)
  await ask(old.page, 'A question the old account asked')
  expect(await chatsOf(old.page)).toHaveLength(1)
  // A link made while the person was still there.
  const oldLink = await inviteUrl()
  await old.context.close()

  await page.reload()
  const rows = page.getByTestId('people-table').locator('tbody tr').filter({ hasText: name })
  await rows.locator('summary').click()
  await rows.getByRole('button', { name: 'Remove', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText(`${name} will be signed out and cannot sign in again with this account.`)
  await expect(dialog).toContainText('The new account cannot see the old chats.')
  await dialog.getByRole('button', { name: 'Remove', exact: true }).click()
  await expect(rows).toHaveCount(0)

  const dead = await browser.newContext()
  const visitor = await dead.newPage()
  await visitor.goto(oldLink)
  await expect(visitor.getByRole('alert')).toContainText('This invite link has expired or was already used.')
  await expect(visitor.locator('#member-invite-password')).toHaveCount(0)
  await shot(visitor, 'member-old-link-after-removal')
  await dead.close()

  const again = await join(browser, await inviteUrl(), name)
  expect(await chatsOf(again.page)).toHaveLength(0)
  await expect(again.page.getByText('A question the old account asked')).toHaveCount(0)
  await again.context.close()

  await page.reload()
  await expect(rows).toHaveCount(1)
  await expect(rows).not.toHaveClass(/removed-row/)
  await page.getByLabel('Show removed').check()
  await expect(rows).toHaveCount(2)
  const gone = rows.filter({ hasText: 'Old account, removed' })
  await expect(gone).toContainText(`was ${email}`)
  await expect(rows.filter({ hasNotText: 'Old account, removed' })).toContainText(email)

  // The old account's records can still be taken out.
  await gone.locator('summary').click()
  const download = page.waitForEvent('download')
  await gone.getByRole('button', { name: 'Export records' }).click()
  await page.locator('#export-reason').fill('Records request')
  await page.getByRole('dialog').getByRole('button', { name: 'Export records' }).click()
  const file = readFileSync(await (await download).path())
  expect(file.length).toBeGreaterThan(100)
  const log = await (await page.request.get('/admin/records/log?action=member_removed')).json()
  const entry = log.find((one: { person_name: string }) => one.person_name === name)
  // The old account's one chat is what the removal entry counts.
  expect(entry?.chat_count).toBe(1)
  await page.goto('/records')
  await expect(page.getByTestId('records-log-table')).toContainText('Member removed')
  await page.goto('/staff-activity')
  await expect(page.locator('tbody tr').filter({ hasText: name }).filter({ hasText: 'Member removed' })).toContainText(email)
})

test('a removed staff member is listed with the former address and can be invited again', async ({
  page,
  browser,
}) => {
  const stamp = Date.now()
  const email = `e2e-staffreturn-${stamp}@example.test`
  const name = `E2E staff return ${stamp}`
  await page.goto('/people')
  const origin = new URL(page.url()).origin
  const accept = async () => {
    const invite = await post(page, '/admin/staff', { email, role: 'staff' })
    const context = await browser.newContext()
    const visitor = await context.newPage()
    await visitor.goto(`${origin}/accept-invite/${invite.token}`)
    await visitor.locator('#invite-name').fill(name)
    await visitor.locator('#invite-password').fill('staff-password-123')
    await visitor.locator('#invite-confirm').fill('staff-password-123')
    const answer = visitor.waitForResponse((response) => response.url().endsWith('/auth/accept-invite'))
    await visitor.getByRole('button', { name: 'Create my account' }).click()
    expect((await answer).ok()).toBe(true)
    await context.close()
  }
  await accept()
  const staff = await (await page.request.get('/admin/staff')).json()
  const id = staff.find((person: { email: string }) => person.email === email).id
  const removed = await page.request.delete(`/admin/staff/${id}`, { headers: browserRequestHeaders() })
  expect(removed.ok(), `${removed.status()} ${await removed.text()}`).toBe(true)
  await accept()

  await page.reload()
  const rows = page.getByTestId('people-table').locator('tbody tr').filter({ hasText: name })
  await expect(rows).toHaveCount(1)
  await page.getByLabel('Show removed').check()
  await expect(rows).toHaveCount(2)
  await expect(rows.filter({ hasText: 'Old account, removed' })).toContainText(`was ${email}`)
  await shot(page, 'people-removed-and-new')
})

test('a guest who is given a member account becomes a member', async ({ page, browser }) => {
  const stamp = Date.now()
  const email = `e2e-guest-${stamp}@example.test`
  const name = `E2E guest ${stamp}`
  const inviter = await freshStaff(browser, page, 'guest-member')
  const { code } = await post(inviter.page, '/admin/guests', {})
  await inviter.page.context().close()
  await page.goto('/people')
  const origin = new URL(page.url()).origin
  const context = await browser.newContext()
  const guest = await context.newPage()
  await guest.goto(`${origin}/guest/${code}`)
  await guest.locator('#guest-name').fill(name)
  await guest.locator('#guest-email').fill(email)
  await guest.getByRole('button', { name: 'Start chatting' }).click()
  await expect(guest).toHaveURL(/\/(welcome|chat)$/, { timeout: 30_000 })
  await context.close()

  const invite = await post(page, '/admin/members/invite', { email })
  const member = await join(browser, `${origin}/accept-member-invite/${invite.token}`, name)
  await ask(member.page, 'A question the new member asked')
  await member.context.close()

  await page.reload()
  const rows = page.getByTestId('people-table').locator('tbody tr').filter({ hasText: name })
  await expect(rows).toHaveCount(1)
  await expect(rows).toContainText('Member')
  await expect(rows).not.toContainText('Guest')
  await page.goto('/guests')
  await expect(page.locator('tbody tr').filter({ hasText: name })).not.toContainText('Active')
})

test('a saved HTTPS choice asks for the restart, also after a reload', async ({ page }) => {
  const put = async (path: string, data: unknown) => {
    const response = await page.request.put(path, { data, headers: browserRequestHeaders() })
    expect(response.ok(), `${path}: ${response.status()}`).toBeTruthy()
  }
  await put('/admin/setup', { step: 4 })
  await put('/admin/setup/tls', { mode: 'self_signed' })
  // Open the wizard at the model step also when an earlier spec has finished it
  // (a finished wizard starts at step 1). What the hub says about HTTPS is real.
  await page.route('**/admin/setup', async (route) => {
    if (route.request().method() !== 'GET') return route.fallback()
    const response = await route.fetch()
    await route.fulfill({ response, json: { ...(await response.json()), step: 4, completed: false } })
  })
  try {
    await page.goto('/setup')
    await expect(page.getByTestId('restart-needed')).toContainText('A restart is needed')
    await page.reload()
    await expect(page.getByTestId('restart-needed')).toContainText('A restart is needed')
    await shot(page, 'wizard-restart-banner')
  } finally {
    await put('/admin/setup/tls', { mode: 'none' })
    await put('/admin/setup', { step: 2 })
  }
})

test('a session that ended on the welcome page leads to sign-in, and agreeing then works', async ({
  page,
  browser,
}) => {
  const email = `e2e-welcome-${Date.now()}@example.test`
  await page.goto('/people')
  const origin = new URL(page.url()).origin
  const invite = await post(page, '/admin/members/invite', { email })
  const context = await browser.newContext()
  const member = await context.newPage()
  await member.goto(`${origin}/accept-member-invite/${invite.token}`)
  await member.locator('#member-invite-name').fill('E2E welcome')
  await member.locator('#member-invite-password').fill('member-password-123')
  await member.locator('#member-invite-confirm').fill('member-password-123')
  await member.getByRole('button', { name: 'Create my account' }).click()
  await expect(member).toHaveURL(/\/welcome$/, { timeout: 30_000 })
  const agree = member.getByRole('button', { name: 'I agree' })
  await expect(agree).toBeEnabled()

  await context.clearCookies()
  await agree.click()
  await expect(member).toHaveURL(/\/signin$/)
  await member.locator('#signin-email').fill(email)
  await member.locator('#signin-password').fill('member-password-123')
  await member.locator('form').getByRole('button', { name: 'Sign in' }).click()
  await expect(member).toHaveURL(/\/welcome$/, { timeout: 30_000 })
  await agree.click()
  await expect(member).toHaveURL(/\/chat$/)
  await context.close()
})

test('the records rule says days count from the last question', async ({ page }) => {
  await page.goto('/settings')
  const days = page.getByLabel('Delete chats with no new question for (days)')
  await days.fill('3000')
  await page.getByRole('button', { name: 'Save records settings' }).click()
  await expect(page.getByTestId('records-note')).toBeVisible()
  await expect(page.getByTestId('records-summary')).toContainText(
    'after 3000 days with no new question',
  )
  await days.fill('')
  const saved = page.waitForResponse((response) => response.request().method() === 'PUT')
  await page.getByRole('button', { name: 'Save records settings' }).click()
  // Later specs expect no rule, so wait until the hub has it.
  expect((await saved).ok()).toBeTruthy()
  await expect(page.getByTestId('records-summary')).toContainText('until a person deletes')
})

test('activity reads who answered from the real daily totals', async ({ page }) => {
  await page.goto('/chat')
  await page.locator('#chat-input').fill('Say hello')
  await page.getByRole('button', { name: 'Send' }).click()
  await expect(page.getByRole('button', { name: 'Copy reply' }).first()).toBeVisible()

  const day = new Date().toLocaleDateString('sv')
  const metric = await post(page, `/admin/metrics/run?day=${day}`, {})
  expect(metric.answered_by).toMatchObject({ backup: 0 })
  expect(metric.answered_by.this_computer).toBeGreaterThan(0)
  await page.goto('/activity')
  // The split the hub sent, not the older totals ("your computers").
  await expect(page.getByTestId('daily-totals')).toContainText('this computer')
  await expect(page.getByTestId('daily-totals')).not.toContainText('your computers')
  await shot(page, 'activity')
})
