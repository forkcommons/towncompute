import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { browserRequestHeaders, freshStaff } from './helpers'
import { screens } from './screens'

/**
 * What the pages say and do when something is not the happy path: HTTPS off,
 * a failed download, a lost connection, a staff member who must still turn on
 * two-step sign-in. Server answers that are hard to bring about are stubbed.
 */
const SHOTS = screens('plain')

async function shot(page: Page, name: string) {
  for (const [width, height] of [
    [1440, 900],
    [390, 844],
  ]) {
    await page.setViewportSize({ width, height })
    await page.screenshot({ path: `${SHOTS}/${name}-${width}.png`, fullPage: true })
  }
  await page.setViewportSize({ width: 1440, height: 900 })
}

async function axe(page: Page, label: string) {
  const results = await new AxeBuilder({ page }).analyze()
  expect(
    results.violations
      .filter((v) => v.impact === 'serious' || v.impact === 'critical')
      .map((v) => ({ id: v.id, nodes: v.nodes.map((n) => n.target.join(' ')) })),
    `accessibility: ${label}`,
  ).toEqual([])
}

async function wizardAt(page: Page, step: number) {
  const response = await page.request.put('/admin/setup', {
    data: { step },
    headers: browserRequestHeaders(),
  })
  expect(response.ok()).toBe(true)
}

const json = (body: unknown, status = 200) => ({
  status,
  contentType: 'application/json',
  body: JSON.stringify(body),
})

async function signedOut(page: Page) {
  await page.context().clearCookies()
}

/** A member page in English and Spanish, then back to English. */
async function shotBoth(page: Page, name: string) {
  await axe(page, name)
  await shot(page, `${name}-en`)
  await page.getByRole('button', { name: 'Español' }).click()
  await expect(page.locator('html')).toHaveAttribute('lang', 'es')
  await shot(page, `${name}-es`)
  await page.getByRole('button', { name: 'English' }).click()
}

test('https_off: every staff page says so, and where to turn it on', async ({ page }) => {
  await page.goto('/activity')
  const notice = page.getByTestId('no-https')
  await expect(notice).toContainText('This page is not using HTTPS')
  await expect(notice).toContainText('others on your network can read')
  // True both for a saved choice that waits for a restart and behind a proxy.
  await expect(notice).toContainText('after the hub restarts')
  await expect(notice).toContainText('proxy')
  await expect(notice.getByRole('link', { name: 'Check HTTPS in Settings' })).toBeVisible()
  await expect(notice.getByRole('button')).toHaveCount(0)
  await axe(page, 'https notice')
  await shot(page, 'activity-no-https')
})

test('https_off: plain staff are told to ask an administrator', async ({ page, browser }) => {
  const staff = await freshStaff(browser, page, 'nohttps')
  await expect(staff.page.getByTestId('no-https')).toContainText('Ask an administrator')
  await expect(staff.page.getByTestId('no-https').getByRole('link')).toHaveCount(0)
  await staff.page.context().close()
})

test('wizard_https: Not now tells the truth and asks for no restart', async ({ page }) => {
  await wizardAt(page, 3)
  await page.goto('/setup')
  await page.getByRole('radio', { name: 'Not now' }).check()
  await expect(page.getByRole('alert')).toContainText('can connect, but without encryption')
  await expect(page.getByText('Only this computer')).toHaveCount(0)
  await axe(page, 'wizard https step')
  await shot(page, 'wizard-https-none')
  await page.getByRole('button', { name: 'Continue' }).click()
  await expect(page.getByRole('heading', { name: 'AI model' })).toBeVisible()
  // The hub already runs without HTTPS, so there is nothing to restart for.
  await expect(page.getByTestId('restart-needed')).toHaveCount(0)
  await wizardAt(page, 2)
})

test('wizard_https: the printed sheet warns while the address does not work yet', async ({ page }) => {
  await page.route('**/admin/setup', async (route) => {
    const response = await route.fetch()
    const body = await response.json()
    await route.fulfill(
      json({ ...body, step: 7, tls_mode: 'self_signed', public_host: '127.0.0.1', public_port: 443 }),
    )
  })
  await page.goto('/setup')
  await expect(page.getByTestId('address-not-working')).toContainText('does not work yet')
  await shot(page, 'wizard-done-not-working')
})

const MODELS = {
  reachable: true,
  member_model: 'phi4-mini',
  models: [],
  starter_models: [
    {
      name: 'granite-test',
      label: 'Granite test',
      speed_quality: 'Fast.',
      size_bytes: 2_000_000_000,
      sha256: 'x',
      url: 'x',
      license: 'Apache-2.0',
      recommended: true,
      downloaded: false,
    },
  ],
}

test('wizard_download: a failed download can be tried again', async ({ page }) => {
  await wizardAt(page, 4)
  await page.route('**/admin/models', (route) => route.fulfill(json(MODELS)))
  await page.route('**/admin/models/download', (route) =>
    route.fulfill(json({ state: 'downloading', model: 'granite-test' })),
  )
  await page.route('**/admin/models/download-progress', (route) =>
    route.fulfill(json({ state: 'failed', model: 'granite-test', message: 'Disk full.' })),
  )
  await page.goto('/setup')
  const button = page.getByRole('button', { name: 'Download' })
  await button.click()
  await expect(page.getByText('Disk full.')).toBeVisible()
  await expect(button).toBeEnabled()
  await shot(page, 'wizard-download-failed')
  await wizardAt(page, 2)
})

test('wizard_download: a hub that stops answering does not freeze the step', async ({ page }) => {
  test.setTimeout(60_000)
  await wizardAt(page, 4)
  await page.route('**/admin/models', (route) => route.fulfill(json(MODELS)))
  await page.route('**/admin/models/download', (route) =>
    route.fulfill(json({ state: 'downloading', model: 'granite-test' })),
  )
  await page.route('**/admin/models/download-progress', (route) => route.abort())
  await page.goto('/setup')
  const button = page.getByRole('button', { name: 'Download' })
  await button.click()
  await expect(page.getByText(/stopped answering/)).toBeVisible({ timeout: 30_000 })
  await expect(button).toBeEnabled()
  await shot(page, 'wizard-download-lost')
  await wizardAt(page, 2)
})

test('machines_download: a refused download leaves the buttons usable', async ({ page }) => {
  await page.route('**/admin/models/download', (route) =>
    route.fulfill(json({ error: 'No room for this model.' }, 400)),
  )
  await page.goto('/machines')
  const button = page.getByTestId('starter-models').getByRole('button', { name: 'Download' })
  await button.click()
  await expect(page.getByTestId('lucid-message')).toContainText('No room')
  await expect(button).toBeEnabled()
  await expect(page.getByTestId('download-progress')).toHaveCount(0)
  await shot(page, 'machines-download-refused')
})

test('machines_download: progress moves and finishes without Refresh', async ({ page }) => {
  let polls = 0
  await page.route('**/admin/models/download', (route) =>
    route.fulfill(json({ state: 'downloading', model: 'granite-test' })),
  )
  await page.route('**/admin/models/download-progress', (route) => {
    polls += 1
    const state =
      polls === 1 ? { state: 'idle' }
      : polls < 4 ? { state: 'downloading', model: 'granite-test', bytes_done: 1, bytes_total: 2 }
      : { state: 'done', model: 'granite-test' }
    return route.fulfill(json(state))
  })
  await page.goto('/machines')
  await page.getByTestId('starter-models').getByRole('button', { name: 'Download' }).click()
  await expect(page.getByTestId('download-progress')).toBeVisible()
  await shot(page, 'machines-download-progress')
  await expect(page.getByText('The model is ready.')).toBeVisible({ timeout: 20_000 })
})

async function noClipboard(page: Page) {
  // What a browser gives a page served over plain HTTP on the network.
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'clipboard', { value: undefined, configurable: true })
  })
}

test('copy: a member invite link can be copied over plain HTTP', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  const errors: string[] = []
  page.on('pageerror', (error) => errors.push(error.message))
  await noClipboard(page)
  await page.goto('/people')
  await page.getByRole('button', { name: 'Add a member' }).click()
  await page.locator('#member-invite-email').fill(`copy-${Date.now()}@example.test`)
  await page.getByRole('button', { name: 'Make invite link' }).click()
  const box = page.getByTestId('member-invite-link')
  await box.getByRole('button', { name: 'Copy' }).click()
  await expect(box.getByRole('button', { name: 'Copied' })).toBeVisible()
  // Read it back from a page that does have the clipboard.
  const reader = await context.newPage()
  await reader.goto('/signin')
  const held = await reader.evaluate(() => navigator.clipboard.readText())
  expect(held).toBe(await box.locator('input').inputValue())
  expect(errors).toEqual([])
})

test('copy: a refused copy says so instead of claiming success', async ({ page }) => {
  await noClipboard(page)
  await page.addInitScript(() => {
    document.execCommand = () => false
  })
  await page.route('**/admin/lucid/invitations', (route) =>
    route.fulfill(
      json({ invitation: 'b', join_code: 'tcjoin1.example', expires_at: '2026-03-02T10:15:00Z', grant_expires_at: '2026-04-02T10:00:00Z' }),
    ),
  )
  await page.goto('/machines')
  await page.getByRole('button', { name: /Invite a computer/ }).click()
  await page.getByTestId('invitation-code').getByRole('button', { name: 'Copy' }).click()
  await expect(page.getByText(/Could not copy/)).toBeVisible()
  await expect(page.getByText(/Join code copied/)).toHaveCount(0)
})

const sse = (...events: unknown[]) => ({
  status: 200,
  contentType: 'text/event-stream',
  body: events.map((event) => `data: ${JSON.stringify(event)}\n\n`).join(''),
})

async function ask(page: Page, question: string) {
  await page.locator('#chat-input').fill(question)
  await page.locator('#chat-input').press('Enter')
}

test('chat: the finished answer is announced once, and the log stays quiet', async ({ page }) => {
  await page.route('**/me/chats/*/messages', (route) =>
    route.fulfill(
      sse({ choices: [{ delta: { content: 'Hello ' } }] }, { choices: [{ delta: { content: 'neighbour.' } }] }),
    ),
  )
  await page.goto('/chat')
  await ask(page, 'Say hello')
  await expect(page.getByTestId('chat-announce')).toHaveText('Hello neighbour.')
  await expect(page.getByTestId('chat-announce')).toHaveAttribute('role', 'status')
  await expect(page.getByRole('log')).toHaveAttribute('aria-live', 'off')
  await axe(page, 'chat with an answer')
  await shot(page, 'chat-answer')
})

test('chat: an early error leaves no Thinking bubble', async ({ page }) => {
  await page.route('**/me/chats/*/messages', (route) => route.fulfill(sse({ error: 'boom' })))
  await page.goto('/chat')
  await ask(page, 'Fail early')
  await expect(page.getByRole('alert')).toBeVisible()
  await expect(page.getByText('Thinking…')).toHaveCount(0)
  await expect(page.getByTestId('chat-announce')).toHaveText('')
  await shot(page, 'chat-stopped-early')
})

test('chat: Stop before the first word leaves no Thinking bubble', async ({ page }) => {
  await page.route('**/me/chats/*/messages', () => {
    // Never answers: the person presses Stop.
  })
  await page.goto('/chat')
  await ask(page, 'Stop me')
  await page.getByRole('button', { name: 'Stop' }).click()
  await expect(page.getByRole('button', { name: 'Send' })).toBeVisible()
  await expect(page.getByText('Thinking…')).toHaveCount(0)
  await page.unrouteAll({ behavior: 'ignoreErrors' })
})

test('sign_in: a server fault is not called a wrong password', async ({ page }) => {
  await signedOut(page)
  await page.route('**/auth/login', (route) => route.fulfill(json({ error: 'internal error' }, 500)))
  await page.goto('/signin')
  await page.locator('#signin-email').fill('a@example.test')
  await page.locator('#signin-password').fill('password-123')
  await page.getByRole('button', { name: 'Sign in', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('TownCompute did not answer')
  await shot(page, 'signin-no-answer-en')
  await page.getByRole('button', { name: 'Español' }).click()
  await page.getByRole('button', { name: 'Iniciar sesión', exact: true }).click()
  await expect(page.getByRole('alert')).toContainText('TownCompute no respondió')
  await shot(page, 'signin-no-answer-es')
})

test('sign_in: the page says when the hub cannot be reached', async ({ page }) => {
  await signedOut(page)
  await page.route('**/setup/status', (route) => route.abort())
  await page.goto('/signin')
  await expect(page.getByRole('alert')).toContainText('TownCompute did not answer')
})

for (const path of ['/accept-invite/x', '/accept-member-invite/x', '/reset-password/x']) {
  test(`link_check ${path}: a failed check is not called an expired link`, async ({ page }) => {
    await signedOut(page)
    await page.route('**/auth/check-token', (route) => route.abort())
    await page.goto(path)
    await expect(page.getByRole('alert')).toContainText('TownCompute did not answer')
    await expect(page.getByText(/expired/)).toHaveCount(0)
    await shotBoth(page, `link-check${path.slice(0, -2).replace('/', '-')}`)
    await page.unroute('**/auth/check-token')
    await page.route('**/auth/check-token', (route) => route.fulfill(json({ valid: true })))
    await page.getByRole('button', { name: 'Try again' }).click()
    await expect(page.locator('input[type="password"]').first()).toBeVisible()
  })
}

test('staff_invite: a person with two-step sign-in is asked for the code', async ({ page }) => {
  await signedOut(page)
  await page.route('**/auth/check-token', (route) => route.fulfill(json({ valid: true })))
  await page.route('**/auth/accept-invite', (route) =>
    route.fulfill(json({ two_step_required: true, challenge: 'c1' })),
  )
  await page.goto('/accept-invite/x')
  await page.locator('#invite-name').fill('Sam Staff')
  await page.locator('#invite-password').fill('password-123')
  await page.locator('#invite-confirm').fill('password-123')
  await page.getByRole('button', { name: 'Create my account' }).click()
  await expect(page).toHaveURL(/\/signin$/, { timeout: 30_000 })
  await expect(page.getByRole('heading', { name: 'Enter your sign-in code' })).toBeVisible()
  await shot(page, 'staff-invite-two-step')
})

test('guest: the too-many-tries answer is shown', async ({ page }) => {
  await signedOut(page)
  await page.route('**/guest/redeem', (route) =>
    route.fulfill(json({ error: 'x', code: 'too_many_attempts' }, 429)),
  )
  await page.goto('/guest/abc')
  await page.locator('input[type="text"]').fill('Gil')
  await page.locator('input[type="email"]').fill('gil@example.test')
  await page.getByRole('button', { name: 'Start chatting' }).click()
  await expect(page.getByRole('alert')).toContainText('Wait a few minutes')
  await shotBoth(page, 'guest-too-many')
})

test('spanish: the password strength and the page language', async ({ page, browser }) => {
  const context = await browser.newContext({ locale: 'es-ES' })
  const visitor = await context.newPage()
  await visitor.route('**/auth/check-token', (route) => route.fulfill(json({ valid: true })))
  await visitor.goto('/accept-member-invite/x')
  await visitor.locator('input[type="password"]').first().fill('abc')
  await expect(visitor.getByTestId('password-strength')).toHaveText('Seguridad de la contraseña: Muy débil')
  await expect(visitor.locator('html')).toHaveAttribute('lang', 'es')
  await axe(visitor, 'invite in Spanish')
  await shot(visitor, 'invite-password-es')
  await visitor.getByRole('button', { name: 'English' }).click()
  await expect(visitor.getByTestId('password-strength')).toHaveText('Password strength: Very weak')
  await shot(visitor, 'invite-password-en')
  await context.close()

  // Staff pages are written in English, whatever the sidebar language is.
  await page.addInitScript(() => window.localStorage.setItem('tc_lang', 'es'))
  await page.goto('/activity')
  await expect(page.locator('.sidebar')).toHaveAttribute('lang', 'es')
  await expect(page.locator('html')).toHaveAttribute('lang', 'en')
  await shot(page, 'activity-spanish-menu')
})

test('activity: who answered, in plain words', async ({ page }) => {
  await page.route('**/admin/people', (route) =>
    route.fulfill(json([{ id: 'p', display_name: 'Ada', account_id: 'a', role: 'member', status: 'active' }])),
  )
  await page.route('**/admin/metrics*', (route) =>
    route.fulfill(
      json([
        {
          day: '2026-03-02', requests: 4, tokens: 10, tokens_in: 5, tokens_out: 5,
          spend_cents: 0, peer_routed: 1, energy_wh_est: 0.1,
          served_by: { lucid: 3, Cloud: 1 },
          answered_by: { this_computer: 1, other_computer: 2, backup: 1, unknown: 0 },
        },
        {
          day: '2026-03-01', requests: 2, tokens: 10, tokens_in: 5, tokens_out: 5,
          spend_cents: 0, peer_routed: 0, energy_wh_est: 0.1,
          served_by: { lucid: 2 },
        },
      ]),
    ),
  )
  await page.route('**/admin/usage*', (route) =>
    route.fulfill(
      json([
        {
          id: 'u1', account_id: 'a', request_id: 'r1', model: 'm', tokens_in: 1, tokens_out: 1,
          spend_cents: 0, x_lucid_routed_via: 'trusted-circle-sharded', x_lucid_trust_label: null,
          x_lucid_receipt_verified: 'true', x_phase_receipt: null, served_by: 'lucid',
          created_at: '2026-03-02T10:00:00Z',
        },
      ]),
    ),
  )
  await page.goto('/activity')
  const totals = page.getByTestId('daily-totals')
  await expect(totals).toContainText('25% this computer, 50% another computer here, 25% backup service')
  // Without the split from the server, do not claim it was this computer.
  await expect(totals).toContainText('100% your computers')
  await expect(page.getByTestId('activity-table')).toContainText('several computers together')
  await page.getByText('Details: tokens and technical').click()
  await expect(page.getByText('trusted-circle-sharded')).toHaveCount(0)
  await expect(page.getByRole('cell', { name: 'Yes', exact: true })).toBeVisible()
  await axe(page, 'activity')
  await shot(page, 'activity-answered-by')
})

test('staff_activity: settings changes use words, not field names', async ({ page }) => {
  await page.route('**/admin/audit?*', (route) =>
    route.fulfill(
      json({
        page: 1, pages: 1, total: 1,
        rows: [
          {
            id: 1, actor_id: null, actor_name: 'Robin', action: 'settings_changed', target_id: null,
            target_name: null, created_at: '2026-03-02T10:00:00Z',
            detail: { changes: { keep_chat_history: { old: true, new: false }, tls_mode: { old: null, new: 'none' } } },
          },
        ],
      }),
    ),
  )
  await page.goto('/staff-activity')
  await expect(page.getByText('Keep chat history: Yes → No; HTTPS: not set → off')).toBeVisible()
  await shot(page, 'staff-activity')
})

test('people: a member has Reset password, with the warning about old chats', async ({ page }) => {
  const email = `reset-${Date.now()}@example.test`
  await page.route('**/admin/people', async (route) => {
    const response = await route.fetch()
    const rows = await response.json()
    await route.fulfill(
      json([...rows, { id: 'm1', display_name: 'Mo Member', email, role: 'member', staff_role: null, status: 'active', account_id: null, has_active_key: false, key_created_at: null, has_tool_key: false, last_used: null }]),
    )
  })
  await page.goto('/people')
  const row = page.locator('tbody tr').filter({ hasText: email })
  await row.locator('summary').click()
  await row.getByRole('button', { name: 'Reset password' }).click()
  const dialog = page.getByRole('dialog', { name: 'Reset the password for Mo Member?' })
  await expect(dialog).toContainText('backup code')
  await expect(dialog).toContainText('not locked yet will be deleted')
  await axe(page, 'reset password dialog')
  await shot(page, 'people-reset-password')
  await dialog.getByRole('button', { name: 'Make reset link' }).click()
  await expect(page.getByTestId('member-invite-link')).toBeVisible()
})

test('staff: removing a staff member says their chats are kept', async ({ page, browser }) => {
  const staff = await freshStaff(browser, page, 'removeme')
  await staff.page.context().close()
  await page.goto('/staff')
  const row = page.locator('tbody tr').filter({ hasText: staff.email })
  await row.getByRole('button', { name: 'Remove', exact: true }).click()
  await expect(page.getByRole('dialog')).toContainText('chats and usage records are kept')
  await shot(page, 'staff-remove')
})

test('backup_provider: Test connection waits until the changes are saved', async ({ page }) => {
  await page.route('**/admin/overflow', (route) =>
    route.fulfill(
      json([
        {
          id: 'o1', kind: 'openai_compatible', label: 'Test service', base_url: 'https://example.test/v1',
          model: 'm', api_version: null, enabled: true, key_set: true, key_last4: '1234', priority: 1,
        },
      ]),
    ),
  )
  await page.goto('/providers')
  await page.getByRole('button', { name: /^(Edit|Change)/ }).first().click()
  const test = page.getByRole('dialog').getByRole('button', { name: 'Test connection' })
  await expect(test).toBeEnabled()
  await page.locator('#provider-label').fill('Renamed')
  await expect(test).toBeDisabled()
  await expect(page.getByText('Save your changes first, then test.')).toBeVisible()
  await shot(page, 'provider-unsaved')
})

test('settings: where the key file is, and what Not now means', async ({ page }) => {
  await page.goto('/settings')
  await expect(page.getByText('/etc/towncompute/hub.env').first()).toBeVisible()
  await expect(page.getByText(/ProgramData.*TownCompute.*config.*hub\.env/)).toBeVisible()
  await page.locator('input[name="settings-tls"][value="none"]').check()
  await expect(page.getByText(/can connect, but without encryption/).first()).toBeVisible()
  await expect(page.getByText('Only this computer can open')).toHaveCount(0)
  await expect(page.getByLabel('Delete chats with no new question for (days)')).toBeVisible()
  await expect(page.getByText(/Reading a chat does not count/)).toBeVisible()
  await axe(page, 'settings')
  await shot(page, 'settings')
})

test('fields: the border is at least 3 to 1 against what is around it', async ({ page }) => {
  await signedOut(page)
  await page.goto('/signin')
  const ratio = await page.locator('#signin-email').evaluate((input) => {
    const channels = (color: string) => color.match(/\d+(\.\d+)?/g)!.slice(0, 3).map(Number)
    const luminance = (color: string) => {
      const [r, g, b] = channels(color).map((value) => {
        const part = value / 255
        return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4
      })
      return 0.2126 * r + 0.7152 * g + 0.0722 * b
    }
    const contrast = (a: string, b: string) => {
      const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x)
      return (high + 0.05) / (low + 0.05)
    }
    const style = getComputedStyle(input)
    // #f5f7fa is the page background a field can sit on.
    return Math.min(contrast(style.borderTopColor, style.backgroundColor), contrast(style.borderTopColor, 'rgb(245,247,250)'))
  })
  expect(ratio).toBeGreaterThanOrEqual(3)
  await shot(page, 'signin')
})

const MUST_ENROL = { error: 'Set up two-step sign-in first.', code: 'two_step_setup_required' }

for (const path of ['/activity', '/people', '/settings', '/setup']) {
  test(`two_step_required ${path}: leads to the screen that turns it on`, async ({ page }) => {
    await page.route('**/admin/**', (route) => route.fulfill(json(MUST_ENROL, 403)))
    await page.goto(path)
    await expect(page).toHaveURL(/\/security$/)
    await expect(page.getByRole('heading', { name: 'Sign-in security' })).toBeVisible()
    await expect(page.getByTestId('must-enrol')).toBeVisible()
    await expect(page.getByText('Loading…')).toHaveCount(0)
    if (path === '/activity') await shot(page, 'security-must-enrol')
  })
}

async function mustEnrolAccount(page: Page, when: () => boolean = () => true) {
  await page.route('**/auth/me', async (route) => {
    const response = await route.fetch()
    const me = await response.json()
    await route.fulfill(json({ ...me, two_step_required_setup: when() }))
  })
}

test('two_step_required: no refused staff calls, and /setup leads there too', async ({ page }) => {
  await mustEnrolAccount(page)
  const calls: string[] = []
  page.on('request', (request) => {
    const path = new URL(request.url()).pathname
    if (path === '/admin/health' || path === '/admin/reports/open-count') calls.push(path)
  })
  await page.goto('/setup')
  await expect(page).toHaveURL(/\/security$/)
  await expect(page.getByTestId('must-enrol')).toBeVisible()
  await page.waitForTimeout(1500)
  expect(calls).toEqual([])
})

test('two_step_required: turning the rule on moves an admin there at once', async ({ page }) => {
  let saved = false
  await mustEnrolAccount(page, () => saved)
  await page.route('**/admin/org-settings', async (route) => {
    if (route.request().method() !== 'PUT') return route.continue()
    saved = true
    await route.fulfill(json(route.request().postDataJSON()))
  })
  await page.goto('/settings')
  await page.getByLabel(/Require two-step sign-in/).click()
  await expect(page).toHaveURL(/\/security$/)
})

test('two_step_check_failed: says try again and does not send staff to enrolment', async ({
  page,
}) => {
  const text = 'We could not check two-step sign-in just now. Please try again in a minute.'
  await page.route('**/admin/staff', (route) =>
    route.fulfill({ ...json({ error: text, code: 'two_step_check_failed' }), status: 503 }),
  )
  await page.goto('/staff')
  await expect(page.getByText(text)).toBeVisible()
  await expect(page).toHaveURL(/\/staff$/)
})

test('setup: a refused first setup says where to do it', async ({ page }) => {
  await signedOut(page)
  await page.route('**/setup/status', (route) =>
    route.fulfill(json({ needs_setup: true, org_name: null })),
  )
  await page.route('**/setup', (route) => {
    if (route.request().method() !== 'POST') return route.fallback()
    return route.fulfill({ ...json({ error: 'forbidden' }), status: 403 })
  })
  await page.goto('/setup')
  await page.locator('#setup-org').fill('Riverton')
  await page.locator('#setup-name').fill('Sam')
  await page.locator('#setup-email').fill('sam@example.test')
  await page.locator('#setup-password').fill('password-123456')
  await page.locator('#setup-confirm').fill('password-123456')
  await page.getByRole('button', { name: /Create/ }).click()
  await expect(page.getByRole('alert')).toContainText('same local network')
  await expect(page.locator('#setup-org')).toBeEditable()
  await shot(page, 'setup-refused')
})

test('welcome: a notice that cannot be loaded says so', async ({ page }) => {
  await page.route('**/auth/me', async (route) => {
    const response = await route.fetch()
    const me = await response.json()
    await route.fulfill(json({ ...me, role: 'member', staff_role: null, notice_required: true }))
  })
  await page.route('**/me/notice', (route) => route.abort())
  await page.goto('/welcome')
  await expect(page.getByRole('alert')).toContainText('TownCompute did not answer')
  await shotBoth(page, 'welcome-no-answer')
})

const PROXY_REFUSAL = {
  error: 'TownCompute could not tell whether you are on the local network.',
  code: 'proxy_visitor_unknown',
}

async function freshHub(page: Page) {
  await page.route('**/setup/status', (route) =>
    route.fulfill(json({ needs_setup: true, org_name: null })),
  )
}

async function createAdmin(page: Page) {
  await page.locator('#setup-org').fill('Riverton')
  await page.locator('#setup-name').fill('Sam')
  await page.locator('#setup-email').fill('sam@example.test')
  await page.locator('#setup-password').fill('password-123456')
  await page.locator('#setup-confirm').fill('password-123456')
  await page.getByRole('button', { name: 'Create my account' }).click()
}

for (const [locale, words] of [
  ['en-US', 'a trusted proxy did not say who you are'],
  ['es-ES', 'a trusted proxy did not say who you are'],
]) {
  test(`proxy refusal ${locale}: first setup and helper say why`, async ({ browser }) => {
    const context = await browser.newContext({ locale })
    const page = await context.newPage()
    await freshHub(page)
    await page.route('**/setup', (route) => {
      if (route.request().method() !== 'POST') return route.fallback()
      return route.fulfill({ ...json(PROXY_REFUSAL), status: 403 })
    })
    await page.route('**/setup/role', (route) =>
      route.fulfill({ ...json(PROXY_REFUSAL), status: 403 }),
    )
    await page.goto('/setup')
    await createAdmin(page)
    await expect(page.getByRole('alert')).toContainText(words)
    await shot(page, `setup-proxy-refused-${locale.slice(0, 2)}`)
    await page.getByRole('radio', { name: /helper for an existing hub/ }).check()
    await page.locator('#helper-code').fill('tcjoin1.abcdefghij')
    await page.getByRole('button', { name: 'Make this computer a helper' }).click()
    await expect(page.getByRole('alert')).toContainText(words)
    await shot(page, `helper-proxy-refused-${locale.slice(0, 2)}`)
    await context.close()
  })
}

test('helper_setup: a join code the hub does not accept is said in its words', async ({ page }) => {
  await signedOut(page)
  await freshHub(page)
  const text =
    'That join code holds something TownCompute does not accept. Ask the hub for a new one.'
  await page.route('**/setup/role', (route) =>
    route.fulfill({ ...json({ error: text }), status: 400 }),
  )
  await page.goto('/setup')
  await page.getByRole('radio', { name: /helper for an existing hub/ }).check()
  await page.locator('#helper-code').fill('tcjoin1.abcdefghij')
  await page.getByRole('button', { name: 'Make this computer a helper' }).click()
  await expect(page.getByRole('alert')).toContainText(text)
  await shot(page, 'helper-code-refused')
})

const UPDATE = {
  check_enabled: true,
  current_version: '0.2.0',
  source_url: 'https://example.test',
  last_checked_at: null,
  state: 'available',
  latest_version: '0.2.1',
  notes_url: null,
  message: null,
  previous_version: null,
  can_go_back: false,
  rollback_supported: true,
}

test('updates: a failed setup step after an update stands out', async ({ page }) => {
  const message =
    'The last update copied its files, but its setup step failed, so parts of TownCompute may not work. Run the installer again on this computer. The reason is in TownCompute-configure.log in the ProgramData folder.'
  await page.route('**/admin/updates', (route) =>
    route.fulfill(
      json({ ...UPDATE, install_progress: { state: 'failed', message, version: '' } }),
    ),
  )
  await page.goto('/settings')
  const progress = page.getByTestId('update-progress')
  await expect(progress).toHaveText(message)
  await expect(progress).toHaveAttribute('role', 'alert')
  await progress.scrollIntoViewIfNeeded()
  await axe(page, 'failed update')
  await shot(page, 'update-setup-failed')
})

test('updates: the hub’s refusals of a download are shown', async ({ page }) => {
  await page.route('**/admin/updates', (route) => route.fulfill(json(UPDATE)))
  await page.route('**/admin/updates/download', (route) =>
    route.fulfill({
      ...json({ error: 'A download is already running. Wait for it to finish.' }),
      status: 409,
    }),
  )
  await page.goto('/settings')
  await page.getByTestId('update-download').click()
  await expect(page.getByRole('alert')).toContainText('already running')
  await page.getByRole('alert').scrollIntoViewIfNeeded()
  await shot(page, 'update-already-running')
})

async function downloadThatIsForgotten(page: Page) {
  await page.route('**/admin/models/download', (route) =>
    route.fulfill(json({ state: 'downloading', model: 'granite-test' })),
  )
  // What a hub that has restarted answers.
  await page.route('**/admin/models/download-progress', (route) =>
    route.fulfill(json({ state: 'idle' })),
  )
}

test('wizard_download: a restarted hub is said, not waited for', async ({ page }) => {
  await wizardAt(page, 4)
  await page.route('**/admin/models', (route) => route.fulfill(json(MODELS)))
  await downloadThatIsForgotten(page)
  await page.goto('/setup')
  const button = page.getByRole('button', { name: 'Download' })
  await button.click()
  await expect(page.getByText(/download was interrupted/)).toBeVisible({ timeout: 10_000 })
  await expect(button).toBeEnabled()
  await shot(page, 'wizard-download-interrupted')
  await wizardAt(page, 2)
})

test('machines_download: a restarted hub is said', async ({ page }) => {
  await downloadThatIsForgotten(page)
  await page.goto('/machines')
  const button = page.getByTestId('starter-models').getByRole('button', { name: 'Download' })
  await button.click()
  await expect(page.getByTestId('lucid-message')).toContainText('download was interrupted', {
    timeout: 10_000,
  })
  await expect(button).toBeEnabled()
})

test('wizard_download: a reloaded page finds the running download', async ({ page }) => {
  let done = false
  await wizardAt(page, 4)
  await page.route('**/admin/models', (route) => route.fulfill(json(MODELS)))
  await page.route('**/admin/models/download-progress', (route) =>
    route.fulfill(
      json({ state: done ? 'done' : 'downloading', model: 'granite-test', bytes_done: 1, bytes_total: 2 }),
    ),
  )
  await page.goto('/setup')
  await expect(page.getByTestId('download-progress')).toBeVisible()
  await expect(page.getByRole('button', { name: 'Download' })).toBeDisabled()
  done = true
  await expect(page.getByText('The model is ready.')).toBeVisible({ timeout: 10_000 })
  await wizardAt(page, 2)
})

test('activity: one backup answer among many never disappears', async ({ page }) => {
  await page.route('**/admin/metrics*', (route) =>
    route.fulfill(
      json([
        {
          day: '2026-03-02', requests: 200, tokens: 1, tokens_in: 1, tokens_out: 0, spend_cents: 0,
          served_by: { lucid: 199, overflow: 1 }, peer_routed: 0, energy_wh_est: 0,
          energy_factor_wh_per_1k: 0.5, energy_source_url: 'https://example.test',
          computed_at: '2026-03-03T00:00:00Z',
          answered_by: { this_computer: 199, other_computer: 0, backup: 1, unknown: 0 },
        },
      ]),
    ),
  )
  await page.goto('/activity')
  await expect(page.getByTestId('daily-totals')).toContainText('99% this computer, <1% backup service')
  await page.getByText('Details: tokens and energy').click()
  await expect(page.getByRole('columnheader', { name: 'Backup service' })).toBeVisible()
  await shot(page, 'activity-one-backup')
})

async function pendingInviteFor(page: Page, email: string) {
  const response = await page.request.post('/admin/members/invite', {
    data: { email },
    headers: browserRequestHeaders(),
  })
  expect(response.ok()).toBe(true)
}

test('copy: a new link does not start out as copied', async ({ page, context }) => {
  await context.grantPermissions(['clipboard-read', 'clipboard-write'])
  const email = `again-${Date.now()}@example.test`
  await pendingInviteFor(page, email)
  await page.goto('/people')
  const row = page.locator('tbody tr').filter({ hasText: email })
  const dialog = page.getByRole('dialog')
  await row.getByRole('button', { name: 'Copy new link' }).click()
  await dialog.getByRole('button', { name: 'Copy', exact: true }).click()
  await expect(dialog.getByRole('button', { name: 'Copied' })).toBeVisible()
  await dialog.getByRole('button', { name: 'Done' }).click()
  await row.getByRole('button', { name: 'Copy new link' }).click()
  await expect(dialog.getByRole('button', { name: 'Copy', exact: true })).toBeVisible()
  await expect(dialog.getByRole('button', { name: 'Copied' })).toHaveCount(0)
})

for (const status of [409, 403]) {
  test(`two tabs: a setup finished elsewhere is said (${status})`, async ({ page }) => {
    await signedOut(page)
    let done = false
    await page.route('**/setup/status', (route) =>
      route.fulfill(json({ needs_setup: !done, org_name: done ? 'Riverton' : null })),
    )
    await page.route('**/setup', (route) => {
      if (route.request().method() !== 'POST') return route.fallback()
      return route.fulfill({ ...json({ error: 'forbidden' }), status })
    })
    await page.route('**/setup/role', (route) =>
      route.fulfill({ ...json({ error: 'forbidden' }), status: 403 }),
    )
    await page.goto('/setup')
    await expect(page.locator('#setup-org')).toBeVisible()
    done = true
    await createAdmin(page)
    await expect(page.getByRole('alert')).toContainText('set up already')
    await expect(page.getByRole('alert')).not.toContainText('local network')
    await page.getByRole('radio', { name: /helper for an existing hub/ }).check()
    await page.locator('#helper-code').fill('tcjoin1.abcdefghij')
    await page.getByRole('button', { name: 'Make this computer a helper' }).click()
    await expect(page.getByRole('alert')).toContainText('set up already')
    if (status === 409) await shot(page, 'setup-already-done')
  })
}

const RESTART_WARNING = {
  overall: 'warning',
  checked_at: '2026-03-02T10:00:00Z',
  parts: [
    { key: 'https', name: 'HTTPS', state: 'warning', message: 'New HTTPS settings are saved. Restart TownCompute to use them.' },
  ],
}

test('wizard_https: the restart is still asked for after a reload', async ({ page }) => {
  await wizardAt(page, 4)
  await page.route('**/admin/health', (route) => route.fulfill(json(RESTART_WARNING)))
  await page.route('**/admin/models', (route) => route.fulfill(json(MODELS)))
  await page.goto('/setup')
  await expect(page.getByTestId('restart-needed')).toContainText('A restart is needed')
  await page.reload()
  await expect(page.getByTestId('restart-needed')).toContainText('A restart is needed')
  await wizardAt(page, 2)
})

test('wizard_https: an automatic certificate asks for the restart too', async ({ page }) => {
  let saved = false
  await wizardAt(page, 3)
  await page.route('**/admin/health', (route) =>
    route.fulfill(json(saved ? RESTART_WARNING : { ...RESTART_WARNING, parts: [] })),
  )
  await page.route('**/admin/https/acme/settings', (route) => {
    if (route.request().method() !== 'PUT') return route.fallback()
    saved = true
    return route.fulfill(
      json({ domain: 'hub.example.org', email: 'a@example.org', challenge: 'http-01', staging: true, dns_provider: null, dns_zone: null, dns_token_set: false, restart_required: true }),
    )
  })
  await page.goto('/setup')
  // The form fills itself from the hub first; typing before that is overwritten.
  const loaded = page.waitForResponse((response) => response.url().endsWith('/admin/https/acme/settings'))
  await page.getByRole('radio', { name: /Automatic certificate/ }).check()
  await loaded
  await expect(page.locator('#acme-challenge')).toHaveValue('dns-01')
  await expect(page.getByTestId('restart-needed')).toHaveCount(0)
  await page.locator('#acme-domain').fill('hub.example.org')
  await page.locator('#acme-email').fill('a@example.org')
  await page.getByTestId('acme-save').click()
  await expect(page.getByTestId('restart-needed')).toBeVisible()
  await wizardAt(page, 2)
})

test('hub_back: the page stops saying the hub cannot be reached', async ({ page }) => {
  await signedOut(page)
  let down = true
  await page.route('**/setup/status', (route) => (down ? route.abort() : route.fallback()))
  await page.goto('/signin')
  const alert = page.getByText(/did not answer|cannot be reached|could not reach/i)
  await expect(alert).toBeVisible()
  down = false
  await expect(alert).toHaveCount(0, { timeout: 15_000 })
})

test('hub_back: coming back to the page asks at once', async ({ page }) => {
  await signedOut(page)
  let down = true
  await page.route('**/setup/status', (route) => (down ? route.abort() : route.fallback()))
  await page.goto('/signin')
  const alert = page.getByText(/did not answer|cannot be reached|could not reach/i)
  await expect(alert).toBeVisible()
  down = false
  await page.evaluate(() => window.dispatchEvent(new Event('focus')))
  await expect(alert).toHaveCount(0, { timeout: 2_000 })
})

test('hub_back: a failed refresh does not sign the person out', async ({ page }) => {
  let fail = false
  await page.route('**/auth/me', (route) =>
    fail ? route.fulfill({ ...json({ error: 'busy' }), status: 500 }) : route.fallback(),
  )
  await page.route('**/admin/org-settings', async (route) => {
    if (route.request().method() !== 'PUT') return route.fallback()
    fail = true
    await route.fulfill(json(route.request().postDataJSON()))
  })
  await page.goto('/settings')
  await page.getByLabel(/Require two-step sign-in/).click()
  await expect(page.getByText(/Every staff member must turn on/)).toBeVisible()
  await page.waitForTimeout(500)
  await expect(page).toHaveURL(/\/settings$/)
})

test('first setup in a Spanish browser is one language', async ({ browser }) => {
  const context = await browser.newContext({ locale: 'es-ES' })
  const page = await context.newPage()
  await freshHub(page)
  await page.route('**/setup', (route) => {
    if (route.request().method() !== 'POST') return route.fallback()
    return route.fulfill({ ...json(PROXY_REFUSAL), status: 403 })
  })
  await page.goto('/setup')
  await page.locator('#setup-password').fill('abc')
  await expect(page.getByTestId('password-strength')).toHaveText('Password strength: Very weak')
  await createAdmin(page)
  await expect(page.getByRole('alert')).toContainText('a trusted proxy did not say who you are')
  await expect(page.locator('html')).toHaveAttribute('lang', 'en')
  await shot(page, 'setup-spanish-browser')
  await context.close()
})

test('settings: the backups screen says which old copies are deleted', async ({ page }) => {
  await page.goto('/settings')
  const section = page.getByRole('region', { name: 'Backups' })
  await expect(section).toContainText('Files this hub did not make are never deleted.')
  await expect(section).toContainText('newest copy that can be read is always kept')
})

test('settings: HTTPS that is already off is not offered to turn off', async ({ page }) => {
  await page.route('**/admin/setup', async (route) => {
    if (route.request().method() !== 'GET') return route.fallback()
    const response = await route.fetch()
    await route.fulfill(json({ ...(await response.json()), tls_mode: 'none' }))
  })
  await page.goto('/settings')
  // The choices open once the saved setting is in.
  await expect(page.getByRole('radio', { name: /Not now/ })).toBeEnabled()
  await expect(page.getByRole('radio', { name: /Not now/ })).toBeChecked()
  await expect(page.getByRole('button', { name: 'Turn HTTPS off' })).toBeDisabled()
})

test('people: the actions of the last row are not cut off', async ({ page }) => {
  await page.goto('/people')
  const row = page.getByTestId('people-table').locator('tbody tr').last()
  await row.locator('summary').click()
  const buttons = row.locator('.row-menu-list button')
  const last = buttons.last()
  const inside = await last.evaluate((button) => {
    const card = button.closest('.table-card') as HTMLElement
    return button.getBoundingClientRect().bottom <= card.getBoundingClientRect().bottom + 0.5
  })
  expect(inside).toBe(true)
  await shot(page, 'people-last-row-actions')
})

test('staff invite: a paused account is said in plain words', async ({ page, browser }) => {
  const invite = await page.request.post('/admin/staff', {
    data: { email: `shut-${Date.now()}@example.test`, role: 'staff' },
    headers: browserRequestHeaders(),
  })
  const { token } = await invite.json()
  await page.goto('/people')
  const context = await browser.newContext()
  const visitor = await context.newPage()
  await visitor.route('**/auth/accept-invite', (route) =>
    route.fulfill({ ...json({ error: 'This person is paused. Restore them on the People screen first.' }), status: 409 }),
  )
  await visitor.goto(`${new URL(page.url()).origin}/accept-invite/${token}`)
  await visitor.locator('#invite-name').fill('Shut Out')
  await visitor.locator('#invite-password').fill('another-password-123')
  await visitor.locator('#invite-confirm').fill('another-password-123')
  await visitor.getByRole('button', { name: 'Create my account' }).click()
  await expect(visitor.getByRole('alert')).toContainText(
    'This invite cannot be used because the account is paused.',
  )
  await expect(visitor.getByRole('alert')).not.toContainText('removed')
  await context.close()
})

test('settings: after the automatic certificate is saved HTTPS can be turned off', async ({ page }) => {
  await page.route('**/admin/setup', async (route) => {
    if (route.request().method() !== 'GET') return route.fallback()
    const response = await route.fetch()
    await route.fulfill(json({ ...(await response.json()), tls_mode: 'none' }))
  })
  await page.route('**/admin/https/acme/settings', (route) => {
    if (route.request().method() !== 'PUT') return route.fallback()
    return route.fulfill(
      json({ domain: 'hub.example.org', email: 'a@example.org', challenge: 'http-01', staging: true, dns_provider: null, dns_zone: null, dns_token_set: false, restart_required: true }),
    )
  })
  await page.goto('/settings')
  await expect(page.getByRole('radio', { name: /Not now/ })).toBeChecked()
  // The form fills itself from the hub first; typing before that is overwritten.
  const loaded = page.waitForResponse((response) => response.url().endsWith('/admin/https/acme/settings'))
  await page.getByRole('radio', { name: /Automatic certificate/ }).check()
  await loaded
  await expect(page.locator('#acme-challenge')).toHaveValue('dns-01')
  await page.locator('#acme-domain').fill('hub.example.org')
  await page.locator('#acme-email').fill('a@example.org')
  await page.getByTestId('acme-save').click()
  await expect(page.getByText(/Saved. A restart is needed/)).toBeVisible()
  await page.getByRole('radio', { name: /Not now/ }).check()
  await expect(page.getByRole('button', { name: 'Turn HTTPS off' })).toBeEnabled()
})

test('people: a paused member is not offered a password reset', async ({ page }) => {
  const email = `paused-${Date.now()}@example.test`
  await page.route('**/admin/people', async (route) => {
    const response = await route.fetch()
    const rows = await response.json()
    await route.fulfill(
      json([...rows, { id: 'p1', display_name: 'Pat Paused', email, role: 'member', staff_role: null, status: 'suspended', account_id: null, has_active_key: false, key_created_at: null, has_tool_key: false, last_used: null }]),
    )
  })
  await page.goto('/people')
  const row = page.locator('tbody tr').filter({ hasText: email })
  await row.locator('summary').click()
  await expect(row.getByRole('button', { name: 'Restore' })).toBeVisible()
  await expect(row.getByRole('button', { name: 'Reset password' })).toHaveCount(0)
})

test('welcome: an answered error is not called silence', async ({ page }) => {
  const me = await (await page.request.get('/auth/me')).json()
  await page.route('**/auth/me', (route) =>
    route.fulfill(json({ ...me, role: 'member', staff_role: null, notice_required: true })),
  )
  let answer = true
  await page.route('**/me/notice', (route) =>
    answer ? route.fulfill({ ...json({ error: 'internal error' }), status: 500 }) : route.abort(),
  )
  await page.goto('/welcome')
  const alert = page.getByRole('alert')
  await expect(alert).toHaveText('Something went wrong. Please try again.')
  await page.getByRole('button', { name: 'Español' }).click()
  await expect(alert).toHaveText('Algo salió mal. Inténtalo de nuevo.')
  await page.getByRole('button', { name: 'English' }).click()
  // No answer at all is still said as that.
  answer = false
  await page.reload()
  await expect(alert).toContainText('TownCompute did not answer')
})

for (const [locale, words] of [
  ['en-US', 'This is the only admin. Make another admin first.'],
  ['es-ES', 'Esta es la única cuenta de administrador.'],
] as const) {
  test(`staff invite ${locale}: the only admin is not called paused`, async ({ page, browser }) => {
    const invite = await page.request.post('/admin/staff', {
      data: { email: `only-${locale}-${Date.now()}@example.test`, role: 'staff' },
      headers: browserRequestHeaders(),
    })
    const { token } = await invite.json()
    await page.goto('/people')
    const context = await browser.newContext({ locale })
    const visitor = await context.newPage()
    // The hub's own sentence (service/src/accounts.rs).
    await visitor.route('**/auth/accept-invite', (route) =>
      route.fulfill({ ...json({ error: 'This is the only admin. Make another admin first. Nothing was changed.' }), status: 409 }),
    )
    await visitor.goto(`${new URL(page.url()).origin}/accept-invite/${token}`)
    await visitor.locator('#invite-name').fill('Only Admin')
    await visitor.locator('#invite-password').fill('another-password-123')
    await visitor.locator('#invite-confirm').fill('another-password-123')
    await visitor.locator('button[type="submit"]').click()
    await expect(visitor.getByRole('alert')).toContainText(words)
    await context.close()
  })
}

test('people: a removed account and the new one with the same address are told apart', async ({ page }) => {
  const person = { display_name: 'Rae Return', email: 'rae@example.test', role: 'member', staff_role: null, account_id: null, has_active_key: false, key_created_at: null, has_tool_key: false, last_used: null }
  await page.route('**/admin/people*', async (route) => {
    const response = await route.fetch()
    const rows = await response.json()
    const old = { ...person, id: 'old1', status: 'removed', email: null, former_email: 'rae@example.test' }
    // As the hub does: removed people only when they are asked for.
    const all = route.request().url().includes('include_removed=true')
    const staff = { ...old, id: 'old2', display_name: 'Sam Former', role: 'staff', staff_role: 'staff', former_email: 'sam@example.test' }
    // Only administrators get the former address; other staff get null.
    const unknown = { ...old, id: 'old3', display_name: 'Uma Unknown', former_email: null }
    await route.fulfill(json([...rows, { ...person, id: 'new1', status: 'active' }, ...(all ? [old, staff, unknown] : [])]))
  })
  await page.goto('/people')
  const rows = page.getByTestId('people-table').locator('tbody tr').filter({ hasText: 'Rae Return' })
  await expect(rows).toHaveCount(1)
  await page.getByLabel('Show removed').check()
  await expect(rows).toHaveCount(2)
  const old = rows.filter({ hasText: 'Old account, removed' })
  await expect(old).toHaveCount(1)
  await expect(old).toHaveClass(/removed-row/)
  await expect(old).toContainText('was rae@example.test')
  await expect(page.getByTestId('people-table').locator('tbody tr').filter({ hasText: 'Sam Former' })).toContainText('was sam@example.test')
  const colour = (element: Element) => getComputedStyle(element).backgroundColor
  // The whole row, the actions cell too.
  const cells = await old.locator('td').evaluateAll((all) => all.map((cell) => getComputedStyle(cell).backgroundColor))
  expect(new Set(cells).size).toBe(1)
  const bare = page.getByTestId('people-table').locator('tbody tr').filter({ hasText: 'Uma Unknown' })
  await expect(bare).not.toContainText('was ')
  await shot(page, 'people-removed-and-new')
  await page.setViewportSize({ width: 390, height: 844 })
  // No address to show: no empty Email line on the card.
  await expect(bare.locator('td[data-label="Email"]')).toBeHidden()
  await expect(old.locator('td[data-label="Email"]')).toBeVisible()
  // The whole card on a phone.
  expect(await old.evaluate(colour)).toBe(cells[0])
  // Name and role together, the note below them.
  for (const row of [old, rows.filter({ hasNotText: 'Old account' })]) {
    const name = await row.locator('.person-name').boundingBox()
    const role = await row.locator('.person-role').boundingBox()
    expect(Math.abs(role!.y - name!.y)).toBeLessThan(8)
    expect(role!.x - (name!.x + name!.width)).toBeLessThan(12)
  }
  const role = await old.locator('.person-role').boundingBox()
  const note = await old.getByText('Old account, removed').boundingBox()
  expect(note!.y).toBeGreaterThanOrEqual(role!.y + role!.height - 2)
  await page.setViewportSize({ width: 1440, height: 900 })
  await rows.filter({ hasNotText: 'Old account, removed' }).locator('summary').click()
  await page.getByRole('button', { name: 'Remove', exact: true }).click()
  const dialog = page.getByRole('dialog')
  await expect(dialog).toContainText('invite the same email address again')
  await expect(dialog).toContainText('new, empty account')
  await expect(dialog).toContainText('cannot see the old chats')
  await shot(page, 'people-remove-dialog')
})

/** Hold back one read until the test lets it through. */
async function heldBack(page: Page, url: string, values: (saved: object) => object) {
  let release = () => {}
  const held = new Promise<void>((resolve) => {
    release = resolve
  })
  await page.route(url, async (route) => {
    if (route.request().method() !== 'GET') return route.fallback()
    const response = await route.fetch()
    await held
    await route.fulfill({ response, json: { ...(await response.json()), ...values({}) } })
  })
  return () => release()
}

test('settings: the automatic certificate form takes no typing until its saved values are there', async ({ page }) => {
  const release = await heldBack(page, '**/admin/https/acme/settings', () => ({
    domain: 'saved.example.org', email: 'saved@example.org', challenge: 'http-01', staging: true, dns_zone: null, dns_token_set: false,
  }))
  await page.goto('/settings')
  await page.getByRole('radio', { name: /Automatic certificate/ }).check()
  await expect(page.locator('#acme-domain')).toBeDisabled()
  await expect(page.locator('#acme-email')).toBeDisabled()
  await expect(page.locator('#acme-challenge')).toBeDisabled()
  await expect(page.getByTestId('acme-save')).toBeDisabled()
  release()
  await expect(page.locator('#acme-domain')).toBeEnabled()
  await expect(page.locator('#acme-domain')).toHaveValue('saved.example.org')
  await page.locator('#acme-domain').fill('typed.example.org')
  await expect(page.locator('#acme-domain')).toHaveValue('typed.example.org')
})

test('settings: the HTTPS choice cannot be made before the saved one is shown', async ({ page }) => {
  const release = await heldBack(page, '**/admin/setup', () => ({ tls_mode: 'self_signed' }))
  await page.goto('/settings')
  await expect(page.getByRole('radio', { name: 'Not now' })).toBeDisabled()
  await expect(page.getByRole('radio', { name: /I already have a certificate/ })).toBeDisabled()
  release()
  await expect(page.getByRole('radio', { name: 'Make a test certificate' })).toBeChecked()
  await expect(page.getByRole('radio', { name: 'Not now' })).toBeEnabled()
})

test('helper_setup: a lost page is not called Helper ready', async ({ page }) => {
  await signedOut(page)
  await page.route('**/setup/status', (route) => route.fulfill(json({ needs_setup: true, org_name: '' })))
  await page.route('**/setup/role', (route) => route.fulfill(json({ state: 'waiting', message: '' })))
  await page.route('**/setup/role/status', (route) => route.abort())
  await page.goto('/setup')
  await page.getByRole('radio', { name: /helper/i }).check()
  await page.locator('#helper-code').fill('tcjoin1.abc')
  await page.getByRole('button', { name: 'Make this computer a helper' }).click()
  await expect(page.getByText(/lost contact/)).toBeVisible({ timeout: 30_000 })
  await expect(page.getByRole('heading', { name: 'Helper ready' })).toHaveCount(0)
  await shot(page, 'helper-lost-contact')
})
