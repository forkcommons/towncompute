// A full screenshot tour of every page, dialog and state, at desktop and
// phone widths, with an axe summary. It changes nothing in the product.
//
// Run: pnpm exec playwright test -c playwright.ux.config.ts
import { execFileSync } from 'node:child_process'
import { mkdirSync, writeFileSync } from 'node:fs'
import AxeBuilder from '@axe-core/playwright'
import {
  expect,
  test,
  type Browser,
  type BrowserContext,
  type Locator,
  type Page,
} from '@playwright/test'
import {
  ADMIN,
  GUESTS,
  MEMBERS,
  PASSWORD,
  insertGuestInvite,
  STAFF,
  seedPeople,
  seedProviders,
  runSql,
  seedUsageHistory,
  startFakeSmtp,
} from './ux_fixtures'
import { browserRequestHeaders, passChatLock } from './helpers'

const OUT = process.env.TC_UX_OUT ?? 'C:/dev/phase-logs/uxpass/before'
// CI points these at a runner temp folder; the coordinator's PC keeps the
// familiar phase-logs paths.
const BACKUP_DIR = process.env.TC_UX_BACKUPS ?? 'C:/dev/phase-logs/uxpass/backups'
const DASHBOARD_PORT = process.env.TC_UX_DASHBOARD_PORT ?? '5175'
const ORIGIN = process.env.TC_UX_DASHBOARD_URL ?? `http://127.0.0.1:${DASHBOARD_PORT}`
const DB_URL = process.env.TC_TEST_DATABASE_URL ?? ''

test.describe.configure({ mode: 'serial' })
test.setTimeout(900_000)

let counter = 0
const indexLines: string[] = []
const axeRows: { label: string; serious: number; critical: number; ids: string }[] = []
const axeSeen = new Set<string>()

mkdirSync(OUT, { recursive: true })
mkdirSync(BACKUP_DIR, { recursive: true })

async function axe(page: Page, label: string): Promise<void> {
  if (axeSeen.has(label)) return
  axeSeen.add(label)
  console.log(`[ux] axe ${label}`)
  const results = await Promise.race([
    new AxeBuilder({ page }).analyze(),
    new Promise<never>((_, reject) =>
      setTimeout(() => reject(new Error('axe timed out')), 30_000),
    ),
  ]).catch((error: Error) => {
    axeRows.push({ label, serious: 0, critical: 0, ids: `axe error: ${error.message}` })
    return null
  })
  if (!results) return
  const serious = results.violations.filter((v) => v.impact === 'serious')
  const critical = results.violations.filter((v) => v.impact === 'critical')
  const ids = [...critical, ...serious]
    .map((v) => v.id)
    .filter((id, at, all) => all.indexOf(id) === at)
  axeRows.push({
    label,
    serious: serious.length,
    critical: critical.length,
    ids: ids.join(', ') || '—',
  })
}

/** One state: run axe at desktop, then a full-page PNG at each width. */
async function capture(
  page: Page,
  area: string,
  state: string,
  shows: string,
  reach: string,
  odd = '',
  options: { viewport?: boolean; anchor?: Locator } = {},
): Promise<void> {
  counter += 1
  const nn = String(counter).padStart(3, '0')
  console.log(`[ux] capture ${nn} ${area}/${state}`)
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.waitForTimeout(250)
  await axe(page, `${area}/${state}`)
  // A fixed dialog is centred in the viewport; a full-page shot moves it to
  // the middle of the long image. Shots with a dialog open stay viewport-sized.
  const dialogOpen = (await page.locator('.modal[role="dialog"], .drawer[role="dialog"]').count()) > 0
  const viewportOnly = options.viewport === true
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 })
    await page.waitForTimeout(200)
    const file = `${nn}-${area}-${state}-${width}.png`
    if (options.anchor) {
      // Keep the open popover's row on screen at both widths.
      await options.anchor.evaluate((el) => el.scrollIntoView({ block: 'center' }))
      await page.waitForTimeout(200)
    } else if (dialogOpen) {
      await page.evaluate(() => window.scrollTo(0, 0))
    }
    await page.screenshot({
      path: `${OUT}/${file}`,
      fullPage: !dialogOpen && !viewportOnly,
      timeout: 60_000,
    })
    indexLines.push(
      `- \`${file}\` — ${shows}. Reach: ${reach}.${
        odd ? ` Odd: ${odd}.` : ''
      }`,
    )
  }
  await page.setViewportSize({ width: 1440, height: 900 })
}

/** One section on a long page: element shots at each width. */
async function captureSection(
  page: Page,
  area: string,
  state: string,
  selector: string,
  shows: string,
  reach: string,
): Promise<void> {
  counter += 1
  const nn = String(counter).padStart(3, '0')
  console.log(`[ux] section ${nn} ${area}/${state}`)
  for (const width of [1440, 390]) {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 844 })
    await page.waitForTimeout(200)
    const file = `${nn}-${area}-${state}-${width}.png`
    await page.locator(selector).screenshot({ path: `${OUT}/${file}`, timeout: 60_000 })
    indexLines.push(`- \`${file}\` — ${shows} (section detail). Reach: ${reach}.`)
  }
  await page.setViewportSize({ width: 1440, height: 900 })
}

function resetDatabase(): void {
  execFileSync(
    'cargo',
    [
      'run',
      '--quiet',
      '--manifest-path',
      '../service/Cargo.toml',
      '--bin',
      'towncompute-service',
      '--',
      'reset-test-db',
    ],
    {
      cwd: process.cwd(),
      env: {
        ...process.env,
        DATABASE_URL: DB_URL,
        CARGO_TARGET_DIR: '../service/target/uxpass',
      },
      stdio: 'pipe',
      timeout: 600_000,
    },
  )
}

async function signIn(
  browser: Browser,
  email: string,
  password = PASSWORD,
  locale = 'en-US',
): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext({ locale, baseURL: ORIGIN })
  const page = await context.newPage()
  await page.goto('/signin')
  await page.locator('#signin-email').fill(email)
  await page.locator('#signin-password').fill(password)
  await page.getByRole('button', { name: /Sign in|Iniciar sesión/ }).click()
  await expect(page).toHaveURL(/\/(activity|chat|welcome)$/, { timeout: 20_000 })
  if (page.url().endsWith('/chat')) await passChatLock(page)
  return { context, page }
}

/** Sign in with the API, then open a page in the same context. */
async function apiSession(
  browser: Browser,
  email: string,
  password = PASSWORD,
): Promise<{ context: BrowserContext; page: Page; request: BrowserContext['request'] }> {
  const context = await browser.newContext({ baseURL: ORIGIN })
  const response = await context.request.post('/auth/login', {
    data: { email, password },
    headers: browserRequestHeaders(),
  })
  expect(response.ok(), `sign in as ${email}`).toBeTruthy()
  const page = await context.newPage()
  return { context, page, request: context.request }
}

async function openChat(page: Page): Promise<void> {
  await page.goto('/chat')
  await expect(page.locator('#chat-input')).toBeVisible({ timeout: 20_000 })
  await page.waitForTimeout(500)
}

async function goto(page: Page, path: string, heading: string | RegExp): Promise<void> {
  await page.goto(path)
  await expect(page.getByRole('heading', { name: heading }).first()).toBeVisible({
    timeout: 20_000,
  })
  await page.waitForTimeout(300)
}

test.afterAll(() => {
  writeFileSync(
    `${OUT}/INDEX.md`,
    [
      `# Screenshot index (${OUT.includes('after') ? 'after' : 'before'})`,
      '',
      'Every page, dialog and state of TownCompute at 1440x900 and 390x844. ',
      'No product code was changed for this tour.',
      '',
      ...indexLines,
      '',
    ].join('\n'),
  )
  writeFileSync(
    `${OUT}/axe.md`,
    [
      `# axe summary (${OUT.includes('after') ? 'after' : 'before'})`,
      '',
      'Serious and critical violations only, one row per page state. ',
      'Run at 1440x900 with axe-core via @axe-core/playwright.',
      '',
      '| Page | Serious | Critical | Violation ids |',
      '| --- | --- | --- | --- |',
      ...axeRows.map(
        (row) => `| ${row.label} | ${row.serious} | ${row.critical} | ${row.ids} |`,
      ),
      '',
    ].join('\n'),
  )
})

test('1: first run, setup wizard and the empty organization', async ({ page, browser }) => {
  resetDatabase()

  await page.goto('/')
  await expect(page).toHaveURL(/\/setup$/)
  await expect(
    page.getByRole('heading', { name: 'Set up TownCompute' }),
  ).toBeVisible()
  await capture(
    page,
    'setup',
    'first-run',
    'First-run form for a brand-new organization',
    'Open the site before any staff account exists',
  )

  await page.locator('#setup-org').fill(ADMIN.org)
  await page.locator('#setup-name').fill(ADMIN.name)
  await page.locator('#setup-email').fill(ADMIN.email)
  await page.locator('#setup-password').fill(ADMIN.password)
  await page.locator('#setup-confirm').fill(ADMIN.password)
  await capture(
    page,
    'setup',
    'first-run-filled',
    'First-run form filled in, password strength shown',
    'Fill the first-run form',
  )

  await page.getByRole('button', { name: 'Create my account' }).click()
  await expect(page).toHaveURL(/\/setup$/)
  await expect(page.getByRole('heading', { name: 'Address' })).toBeVisible()

  await page.context().storageState({ path: 'e2e/.ux-admin.json' })

  // Creating the account opens the wizard at step 2; go back so step 1 is
  // part of the tour too.
  await goto(page, '/setup', 'Address')
  await page.getByRole('button', { name: 'Back' }).click()
  await expect(
    page.getByRole('heading', { name: 'Organization and admin' }),
  ).toBeVisible()

  const steps = [
    ['organization', 'Organization and admin'],
    ['address', 'Address'],
    ['https', 'HTTPS'],
    ['model', 'AI model'],
    ['test-chat', 'Test chat'],
    ['members', 'Members and email'],
    ['done', 'Done'],
  ] as const
  for (const [index, step] of steps.entries()) {
    await goto(page, '/setup', step[1])
    await capture(
      page,
      'wizard',
      `${String(index + 1).padStart(2, '0')}-${step[0]}`,
      `Setup wizard step ${index + 1}: ${step[1]}`,
      index === 0 ? 'Create the first admin, then open /setup' : 'Continue through the wizard',
    )
    if (index < steps.length - 1) {
      if (index === 0) {
        await page.getByRole('button', { name: 'Continue' }).click()
      } else {
        await page.getByRole('button', { name: 'Skip for now' }).click()
      }
      await page.waitForTimeout(500)
    }
  }
  await page.getByRole('button', { name: 'Finish setup' }).click()
  await expect(page).toHaveURL(/\/activity$/)

  const empties: [string, string, string][] = [
    ['activity', '/activity', 'Activity'],
    ['people', '/people', 'People'],
    ['guests', '/guests', 'Guest invites'],
    ['allowance', '/allowance', 'Monthly allowance'],
    ['providers', '/providers', 'Backup AI services'],
    ['machines', '/machines', 'Your computers'],
    ['status', '/status', 'System status'],
    ['reports', '/reports', 'Problem reports'],
    ['staff', '/staff', 'Staff'],
    ['settings', '/settings', 'Settings'],
    ['records', '/records', 'Records log'],
  ]
  for (const [area, path, heading] of empties) {
    await goto(page, path, heading)
    await capture(
      page,
      area,
      'empty',
      `${heading} with a brand-new organization and no data`,
      `Open ${path} as the first admin`,
    )
  }

  await goto(page, '/chat', 'Ask anything')
  await capture(
    page,
    'chat',
    'empty',
    'Chat page with no conversations yet',
    'Open /chat as the admin',
  )

  const signInContext = await browser.newContext({ baseURL: ORIGIN })
  const signInPage = await signInContext.newPage()
  await signInPage.goto('/signin')
  await expect(
    signInPage.getByRole('heading', { name: ADMIN.org }),
  ).toBeVisible()
  await capture(
    signInPage,
    'auth',
    'sign-in',
    'Sign-in page with guest-code and forgot-password options',
    'Open /signin signed out',
  )
  await signInPage.keyboard.press('Tab')
  await signInPage.keyboard.press('Tab')
  await signInPage.keyboard.press('Tab')
  await capture(
    signInPage,
    'auth',
    'sign-in-focus',
    'Sign-in page after three Tab presses, keyboard focus visible',
    'Open /signin and press Tab three times',
  )
  await signInContext.close()
})

test('2: seed realistic sample data', async ({ browser }) => {
  const admin = await apiSession(browser, ADMIN.email)
  const anon = await browser.newContext({ baseURL: ORIGIN })
  const { memberIds } = await seedPeople(admin.request, anon.request, ORIGIN)
  await anon.close()

  // Three more guest invites with known codes, then redeem each as a guest.
  for (const [index, guest] of GUESTS.slice(1).entries()) {
    const code = `RIVERTON-GUEST-${index + 2}-2026`
    insertGuestInvite(code, DB_URL)
    const guestContext = await browser.newContext({ baseURL: ORIGIN })
    const redeemed = await guestContext.request.post('/guest/redeem', {
      data: { code, name: guest.name, email: guest.email },
      headers: browserRequestHeaders(),
    })
    expect(redeemed.ok(), `redeem guest ${guest.name}`).toBeTruthy()
    await guestContext.close()
  }

  await seedProviders(admin.request)

  // Chat history: four conversations with different shapes of answer.
  const maria = await signIn(browser, MEMBERS[0].email)
  const prompts = [
    'Tell me a long answer about the library schedule.',
    'Show me a markdown example.',
    'What are the library hours? Show a table.',
    'When are you open?',
  ]
  for (const prompt of prompts) {
    await maria.page.locator('.chat-sidebar').getByRole('button', { name: 'New chat' }).first().click()
    await expect(
      maria.page.getByRole('heading', { name: 'Ask anything' }),
    ).toBeVisible()
    await maria.page.locator('#chat-input').fill(prompt)
    await maria.page.getByRole('button', { name: 'Send' }).click()
    await expect(
      maria.page.locator('.message-assistant .markdown').last(),
    ).toBeVisible({ timeout: 60_000 })
    await maria.page.waitForTimeout(800)
  }
  await maria.context.close()

  // A second member with one conversation, so Activity has more than one user.
  const james = await signIn(browser, MEMBERS[4].email)
  await james.page.locator('#chat-input').fill('What can I do at the library?')
  await james.page.getByRole('button', { name: 'Send' }).click()
  await expect(
    james.page.locator('.message-assistant .markdown').last(),
  ).toBeVisible({ timeout: 60_000 })

  // Two problem reports from members.
  await james.page.request.post('/feedback', {
    data: {
      page: '/chat',
      message: 'The Send button did nothing after I typed a question.',
      contact_ok: true,
    },
    headers: browserRequestHeaders(),
  })
  await james.page.request.post('/feedback', {
    data: {
      page: '/chat',
      message: 'The answer was cut off halfway through the second paragraph.',
      contact_ok: false,
    },
    headers: browserRequestHeaders(),
  })
  await james.context.close()

  seedUsageHistory(DB_URL)

  // Fake SMTP so the Email section shows a working setup.
  const smtp = await startFakeSmtp()
  try {
    const saved = await admin.request.put('/admin/email-settings', {
      data: {
        server: '127.0.0.1',
        port: smtp.port,
        security: 'none',
        username: '',
        password: '',
        from_address: 'library@example.test',
        from_name: ADMIN.org,
      },
      headers: browserRequestHeaders(),
    })
    expect(saved.ok()).toBeTruthy()
    await admin.request.post('/admin/email-settings/test', {
      data: { to: ADMIN.email },
      headers: browserRequestHeaders(),
    })
  } finally {
    await smtp.close()
  }

  // Backups: a folder plus one real pg_dump record.
  const backupSettings = await admin.request.put('/admin/backups/settings', {
    data: {
      folder: BACKUP_DIR,
      keep_days: 14,
      daily_time: '02:30',
      enabled: true,
    },
    headers: browserRequestHeaders(),
  })
  expect(backupSettings.ok()).toBeTruthy()
  await admin.request.post('/admin/backups/run', {
    data: {},
    headers: browserRequestHeaders(),
  })

  // A records log entry from an export.
  const exportResponse = await admin.request.get(
    `/admin/people/${memberIds[MEMBERS[0].email]}/records/export?reason=${encodeURIComponent(
      'staff request, December 2026',
    )}`,
  )
  expect(exportResponse.ok()).toBeTruthy()

  await admin.context.close()
})

test('3: every staff screen and dialog with data', async ({ browser }) => {
  const admin = await apiSession(browser, ADMIN.email)
  const page = admin.page

  await goto(page, '/activity', 'Activity')
  await capture(page, 'activity', 'data', 'Activity with 14 days of usage, spend and energy estimates', 'Open /activity after seeding')

  await goto(page, '/people', 'People')
  await capture(page, 'people', 'data', 'People table with 12 members, paused and removed people, pending invites and guests', 'Open /people after seeding')

  await page.getByRole('button', { name: 'Add a member' }).click()
  await expect(page.getByRole('dialog', { name: 'Add a member' })).toBeVisible()
  await capture(page, 'people', 'dialog-add-member', 'Add a member dialog', 'People > Add a member')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()

  const mariaRow = page.getByTestId('people-table').getByRole('row', { name: /Maria Alvarez/ })
  await mariaRow.getByText('Actions', { exact: true }).click()
  await capture(
    page,
    'people',
    'actions-menu',
    'Actions menu open on a member: Pause, Remove, Export records, Delete chat history',
    'People > a member row > Actions',
    '',
    { viewport: true, anchor: mariaRow },
  )
  await mariaRow.getByRole('button', { name: 'Export records' }).click()
  await expect(page.getByRole('dialog', { name: /Export records for/ })).toBeVisible()
  await capture(page, 'people', 'dialog-export-records', 'Export records dialog asking for a reason', 'People > Actions > Export records')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()

  // The row's Actions menu stayed open behind the dialog that just closed.
  await mariaRow.getByRole('button', { name: 'Delete chat history' }).click()
  await expect(page.getByRole('dialog', { name: /chat history for/ })).toBeVisible()
  await capture(page, 'people', 'dialog-delete-chats', 'Delete chat history dialog, first step', 'People > Actions > Delete chat history')
  await page.locator('#delete-chats-reason').fill('staff request, December 2026')
  await page.getByRole('button', { name: 'Continue' }).click()
  await capture(page, 'people', 'dialog-delete-chats-confirm', 'Delete chat history confirmation saying it cannot be undone', 'People > Actions > Delete chat history > Continue')
  await page.getByRole('button', { name: 'Keep the chats' }).click()
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()

  const pausedRow = page.getByTestId('people-table').getByRole('row', { name: /James Okafor/ })
  await pausedRow.getByText('Actions', { exact: true }).click()
  await pausedRow.getByRole('button', { name: 'Remove' }).click()
  await expect(page.getByRole('dialog').first()).toBeVisible()
  await capture(page, 'people', 'dialog-remove-member', 'Remove a member confirmation', 'People > Actions > Remove')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page.getByRole('checkbox', { name: 'Show removed' }).check()
  await capture(page, 'people', 'removed-shown', 'People table with removed people shown', 'People > Show removed')

  await goto(page, '/guests', 'Guest invites')
  await capture(page, 'guests', 'data', 'Guest invites with active and waiting guests', 'Open /guests after seeding')

  // The admin already used this month's guest invite, so a staff member makes
  // the next one and shows the new-code panel.
  const priya = await apiSession(browser, STAFF[0].email)
  await goto(priya.page, '/guests', 'Guest invites')
  await priya.page.getByRole('button', { name: 'Make a guest invite' }).click()
  await expect(priya.page.getByTestId('new-invite-code')).toBeVisible()
  await capture(priya.page, 'guests', 'new-invite', 'A new guest invite code and link', 'Guests > Make a guest invite')
  await priya.context.close()

  await goto(page, '/allowance', 'Monthly allowance')
  await capture(page, 'allowance', 'data', 'Monthly allowance with people, spend and organization limits', 'Open /allowance after seeding')
  const allowanceRow = page.getByTestId('allowance-table').locator('tbody tr').first()
  await allowanceRow.getByRole('button', { name: 'Add credit' }).click()
  await expect(page.getByRole('dialog')).toBeVisible()
  await capture(page, 'allowance', 'dialog-topup', 'Add credit dialog for one person', 'Allowance > a person > Add credit')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()

  await goto(page, '/providers', 'Backup AI services')
  await capture(page, 'providers', 'data', 'Backup AI services with two saved providers', 'Open /providers after seeding')
  await page.getByRole('button', { name: 'Add a backup service' }).click()
  await expect(page.getByRole('dialog', { name: 'Add a backup service' })).toBeVisible()
  await capture(page, 'providers', 'dialog-add', 'Add a backup service dialog', 'Providers > Add provider')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page
    .getByTestId('providers-table')
    .getByRole('row', { name: /Inference Co-op/ })
    .getByRole('button', { name: 'Edit', exact: true })
    .click()
  await expect(page.getByTestId('key-saved')).toBeVisible()
  await capture(page, 'providers', 'dialog-edit', 'Edit a provider, with the saved key masked', 'Providers > Edit')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()

  await goto(page, '/machines', 'Your computers')
  await capture(
    page,
    'machines',
    'overview',
    'Your computers: this computer, sharing rules, network computers, models, big models and AI engine',
    'Open /machines with the stub LUCID',
    'The amber health bar comes from the stub circle reporting one helper offline.',
  )
  for (const [state, testId] of [
    ['sharing-rules', 'sharing-rules'],
    ['network', 'network-computers'],
    ['models', 'models-card'],
    ['big-models', 'big-models'],
    ['ai-engine', 'ai-engine'],
  ] as const) {
    await captureSection(
      page,
      'machines',
      state,
      `[data-testid="${testId}"]`,
      `Your computers section: ${state.replace('-', ' ')}`,
      'Scroll to the section on /machines',
    )
  }

  await goto(page, '/status', 'System status')
  await capture(page, 'status', 'ok', 'System status with every check passing', 'Open /status')

  await goto(page, '/reports', 'Problem reports')
  await capture(page, 'reports', 'data', 'Problem reports with two open reports', 'Open /reports after seeding')

  await goto(page, '/staff', 'Staff')
  await capture(page, 'staff', 'data', 'Staff list with the admin and two staff members', 'Open /staff after seeding')
  await page.getByRole('button', { name: 'Invite staff' }).click()
  await expect(page.getByRole('dialog', { name: 'Invite a staff member' })).toBeVisible()
  await capture(page, 'staff', 'dialog-invite', 'Invite a staff member dialog', 'Staff > Invite staff')
  await page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await page
    .getByRole('button', { name: 'Reset password' })
    .first()
    .click()
  await page.getByRole('button', { name: 'Make reset link' }).click()
  await expect(page.getByRole('dialog', { name: 'Password reset link' })).toBeVisible()
  await capture(page, 'staff', 'dialog-reset', 'Password reset link for a staff member', 'Staff > Reset password')
  await page.getByRole('button', { name: 'Done' }).click()
  await page
    .getByRole('button', { name: 'Remove', exact: true })
    .last()
    .click()
  await expect(page.getByRole('dialog', { name: 'Remove this staff member?' })).toBeVisible()
  await capture(page, 'staff', 'dialog-remove', 'Remove a staff member confirmation', 'Staff > Remove staff member')
  await page.getByRole('button', { name: 'Keep them' }).click()

  await goto(page, '/settings', 'Settings')
  await capture(page, 'settings', 'overview', 'Settings page: setup, Email, Notice for members, Records, Backups', 'Open /settings')
  for (const [state, heading, testId] of [
    ['email', 'Email', 'email-heading'],
    ['notice', 'Notice for members', 'notice-heading'],
    ['records', 'Records', 'records-heading'],
    ['backups', 'Backups', 'backups-heading'],
  ] as const) {
    await captureSection(
      page,
      'settings',
      state,
      `section[aria-labelledby="${testId}"]`,
      `Settings section: ${heading}`,
      'Scroll to the section on /settings',
    )
  }
  await page.getByRole('link', { name: 'Open the setup wizard again' }).click()
  await expect(
    page.getByRole('heading', {
      name: /Organization and admin|Address|HTTPS|AI model|Test chat|Members and email|Done/,
    }),
  ).toBeVisible()
  await capture(page, 'settings', 'wizard-from-settings', 'Setup wizard reopened from Settings', 'Settings > Open the setup wizard again')
  await goto(page, '/records', 'Records log')
  await capture(page, 'records', 'data', 'Records log with the export entry', 'Open /records after seeding')

  // A member's chat page carries the seeded conversations.
  const maria = await signIn(browser, MEMBERS[0].email)
  await openChat(maria.page)
  await maria.page.locator('.chat-list-item').first().click()
  await maria.page.waitForTimeout(500)
  await capture(
    maria.page,
    'chat',
    'history',
    'Member chat page with saved conversations',
    'Sign in as a seeded member and open /chat',
  )
  await maria.page
    .getByRole('button', { name: /Show me a markdown example/ })
    .click()
  await maria.page.waitForTimeout(500)
  await capture(
    maria.page,
    'chat',
    'markdown',
    'A saved answer with a numbered list and a code block',
    'Member chat > Show me a markdown example',
  )
  await maria.page
    .getByRole('button', { name: /What are the library hours/ })
    .click()
  await maria.page.waitForTimeout(500)
  await capture(
    maria.page,
    'chat',
    'table',
    'A saved answer with a Markdown table and a bulleted list',
    'Member chat > What are the library hours?',
  )
  await maria.page
    .getByRole('button', { name: /Tell me a long answer/ })
    .click()
  await maria.page.waitForTimeout(500)
  await capture(
    maria.page,
    'chat',
    'long-answer',
    'A saved long answer with several paragraphs',
    'Member chat > Tell me a long answer',
    'The answer is long enough that the message actions sit at the end of it.',
  )
  await maria.page.getByRole('button', { name: 'Report a problem' }).click()
  await expect(maria.page.getByRole('dialog', { name: 'Report a problem' })).toBeVisible()
  await capture(
    maria.page,
    'chat',
    'dialog-report',
    'Report a problem dialog from the member chat page',
    'Member chat > Report a problem',
  )
  await maria.page.getByRole('button', { name: 'Cancel', exact: true }).click()
  await maria.context.close()

  await admin.context.close()
})

test('4: member pages, Spanish, and the error states', async ({ browser }) => {
  // Sign-in with the wrong password.
  const wrong = await browser.newContext({ baseURL: ORIGIN })
  const wrongPage = await wrong.newPage()
  await wrongPage.goto('/signin')
  await wrongPage.locator('#signin-email').fill(ADMIN.email)
  await wrongPage.locator('#signin-password').fill('not-the-password')
  await wrongPage.getByRole('button', { name: 'Sign in' }).click()
  await expect(wrongPage.locator('.form-error')).toBeVisible()
  await capture(wrongPage, 'errors', 'wrong-password', 'Sign-in error after a wrong password', 'Sign in with a wrong password')
  await wrong.close()

  // An expired (cancelled) staff invite link is refused before any form.
  const admin = await apiSession(browser, ADMIN.email)
  const expiredContext = await browser.newContext({ baseURL: ORIGIN })
  const expiredPage = await expiredContext.newPage()
  await expiredPage.goto('/accept-invite/this-invite-no-longer-exists')
  await expect(expiredPage.locator('.form-error')).toBeVisible({ timeout: 20_000 })
  await capture(
    expiredPage,
    'auth',
    'expired-invite',
    'Expired staff invite link: one plain sentence, no form',
    'Open a cancelled invite link',
  )
  await expiredContext.close()

  // Fresh staff and member invite pages, and the guest code page.
  const memberInvite = (await (
    await admin.request.post('/admin/members/invite', {
      data: {
        email: 'new.member@example.test',
        display_name: 'New Member',
        email_invite: false,
        invite_base: ORIGIN,
      },
      headers: browserRequestHeaders(),
    })
  ).json()) as { token: string }
  const staffInvite = (await (
    await admin.request.post('/admin/staff', {
      data: {
        email: 'new.staff@example.test',
        role: 'staff',
        email_invite: false,
        invite_base: ORIGIN,
      },
      headers: browserRequestHeaders(),
    })
  ).json()) as { token: string }
  const guest = (await (
    await admin.request.post('/admin/guests', {
      data: {},
      headers: browserRequestHeaders(),
    })
  ).json()) as {
    code: string
  }

  const invitePage = await browser.newContext({ baseURL: ORIGIN })
  const memberInvitePage = await invitePage.newPage()
  await memberInvitePage.goto(`/accept-member-invite/${memberInvite.token}`)
  await expect(memberInvitePage.locator('#member-invite-name')).toBeVisible({ timeout: 20_000 })
  await expect(memberInvitePage.getByRole('heading', { name: new RegExp(ADMIN.org) })).toBeVisible()
  await capture(memberInvitePage, 'auth', 'accept-member-invite', 'Member invite page for choosing a name and password', 'Open a member invite link')
  await memberInvitePage.goto(`/accept-invite/${staffInvite.token}`)
  await expect(memberInvitePage.locator('#invite-name')).toBeVisible({ timeout: 20_000 })
  await expect(memberInvitePage.getByRole('heading', { name: new RegExp(ADMIN.org) })).toBeVisible()
  await capture(memberInvitePage, 'auth', 'accept-staff-invite', 'Staff invite page for choosing a name and password', 'Open a staff invite link')
  await memberInvitePage.goto(`/guest/${guest.code}`)
  await expect(memberInvitePage.getByRole('heading', { name: `Join ${ADMIN.org} as a guest` })).toBeVisible()
  await capture(memberInvitePage, 'auth', 'guest-code', 'Guest code page asking for a name and email', 'Open a guest invite link')
  // An unknown reset token is refused before any form.
  await memberInvitePage.goto('/reset-password/example-reset-token')
  await expect(memberInvitePage.locator('.form-error')).toBeVisible({ timeout: 20_000 })
  await capture(memberInvitePage, 'auth', 'reset-password', 'Expired reset link: one plain sentence, no form', 'Open /reset-password/<unknown token>')
  await invitePage.close()

  // A fresh member lands on the welcome notice before chatting.
  const welcomeInvite = (await (
    await admin.request.post('/admin/members/invite', {
      data: {
        email: 'welcome.member@example.test',
        display_name: 'Welcome Member',
        email_invite: false,
        invite_base: ORIGIN,
      },
      headers: browserRequestHeaders(),
    })
  ).json()) as { token: string }
  const welcomeContext = await browser.newContext({ baseURL: ORIGIN })
  const welcomePage = await welcomeContext.newPage()
  await welcomePage.goto(`/accept-member-invite/${welcomeInvite.token}`)
  await welcomePage.locator('#member-invite-name').fill('Welcome Member')
  await welcomePage.locator('#member-invite-password').fill(PASSWORD)
  await welcomePage.locator('#member-invite-confirm').fill(PASSWORD)
  await welcomePage.getByRole('button', { name: 'Create my account' }).click()
  await expect(welcomePage).toHaveURL(/\/welcome$/)
  await capture(welcomePage, 'member', 'welcome', 'Welcome page with the privacy notice before a member can chat',
    'A new member accepts an invite',
    'The notice sits in its own scroll region, so the phone shot shows only the start of it.',
  )
  await welcomePage.getByRole('button', { name: 'I agree' }).click()
  await expect(welcomePage).toHaveURL(/\/chat$/)
  await expect(welcomePage.getByTestId('chat-backup-code')).toBeVisible()
  await capture(welcomePage, 'member', 'backup-code', 'The backup code of the chat lock, shown once',
    'A new member agrees to the notice',
  )
  await welcomeContext.close()

  // The same welcome notice for a Spanish browser.
  const esInvite = (await (
    await admin.request.post('/admin/members/invite', {
      data: {
        email: 'welcome.spanish@example.test',
        display_name: 'Miembro Nuevo',
        email_invite: false,
        invite_base: ORIGIN,
      },
      headers: browserRequestHeaders(),
    })
  ).json()) as { token: string }
  const esContext = await browser.newContext({ baseURL: ORIGIN, locale: 'es-ES' })
  const esWelcome = await esContext.newPage()
  await esWelcome.goto(`/accept-member-invite/${esInvite.token}`)
  await esWelcome.locator('#member-invite-name').fill('Miembro Nuevo')
  await esWelcome.locator('#member-invite-password').fill(PASSWORD)
  await esWelcome.locator('#member-invite-confirm').fill(PASSWORD)
  await esWelcome.getByRole('button', { name: 'Crear mi cuenta' }).click()
  await expect(esWelcome).toHaveURL(/\/welcome$/)
  await capture(
    esWelcome,
    'member',
    'welcome-es',
    'Welcome page and privacy notice in Spanish',
    'A new member with a Spanish browser accepts an invite',
  )
  await esContext.close()

  // A paused member cannot sign in.
  const paused = await browser.newContext({ baseURL: ORIGIN })
  const pausedPage = await paused.newPage()
  await pausedPage.goto('/signin')
  await pausedPage.locator('#signin-email').fill(MEMBERS[1].email)
  await pausedPage.locator('#signin-password').fill(PASSWORD)
  await pausedPage.getByRole('button', { name: 'Sign in' }).click()
  await expect(pausedPage.locator('.form-error')).toBeVisible()
  await capture(pausedPage, 'errors', 'paused-account', 'Sign-in refused because the account is paused', 'Sign in as a paused member')
  await paused.close()

  // The seeded member chats in Spanish.
  const spanish = await signIn(browser, MEMBERS[0].email, PASSWORD, 'es-ES')
  await openChat(spanish.page)
  await capture(spanish.page, 'member', 'chat-es', 'Member chat page in Spanish with saved conversations', 'Sign in as a member with a Spanish browser')
  await spanish.page.locator('.chat-list-item').first().click()
  await spanish.page.waitForTimeout(500)
  await capture(spanish.page, 'member', 'chat-es-answer', 'A saved answer in Spanish', 'Open a chat in the Spanish member page')

  // Keyboard focus on the chat page.
  await spanish.page.locator('body').click({ position: { x: 5, y: 5 } })
  for (let press = 0; press < 4; press += 1) await spanish.page.keyboard.press('Tab')
  await capture(spanish.page, 'member', 'chat-es-focus', 'Chat page after four Tab presses, keyboard focus visible', 'Sign in and press Tab four times')

  // The report dialog in Spanish.
  await spanish.page.getByRole('button', { name: 'Informar un problema' }).click()
  await expect(spanish.page.getByRole('dialog', { name: 'Informar un problema' })).toBeVisible()
  await capture(spanish.page, 'member', 'report-dialog-es', 'Report a problem dialog in Spanish', 'Spanish chat > Informar un problema')
  await spanish.page.getByRole('button', { name: 'Cancelar', exact: true }).click()

  // The AI cannot be reached: the service refuses the request.
  await spanish.page.route('**/me/chats/*/messages', async (route) => {
    await route.fulfill({
      status: 503,
      contentType: 'application/json',
      body: JSON.stringify({
        error: 'The AI service on this computer is not answering. Please try again.',
        code: 'ai_error',
      }),
    })
  })
  await spanish.page.locator('.chat-sidebar').getByRole('button', { name: 'Chat nuevo' }).first().click()
  await spanish.page.locator('#chat-input').fill('¿Cuándo abren?')
  await spanish.page.getByRole('button', { name: 'Enviar' }).click()
  await expect(spanish.page.locator('.chat-error')).toBeVisible()
  await capture(spanish.page, 'errors', 'ai-unreachable', 'Chat error when the AI service is not answering', 'Make the message request fail with ai_error')
  await spanish.page.unroute('**/me/chats/*/messages')

  // Out of allowance: enforce a one-cent monthly limit, then ask.
  const orgSettings = (await (await admin.request.get('/admin/org-settings')).json()) as Record<
    string,
    unknown
  >
  await admin.request.put('/admin/org-settings', {
    data: {
      monthly_allowance_cents: 1,
      mode: 'enforce',
      reminder_at_pct: orgSettings.reminder_at_pct ?? 80,
      grace_days: 0,
      local_only: orgSettings.local_only ?? false,
    },
    headers: browserRequestHeaders(),
  })
  // The member's earlier chats already logged this period's allowance (0,
  // which means "no limit"). Drop that log row so the next chat records the
  // one-cent allowance set above and the exhausted state is real.
  runSql(
    "DELETE FROM allowance_log WHERE account_id = " +
      "(SELECT a.id FROM accounts a JOIN people p ON p.id = a.person_id " +
      "WHERE p.email = 'maria.alvarez@example.test')",
    DB_URL,
  )
  await spanish.page.locator('.chat-sidebar').getByRole('button', { name: 'Chat nuevo' }).first().click()
  await spanish.page.locator('#chat-input').fill('¿Cuál es el horario del sábado?')
  await spanish.page.getByRole('button', { name: 'Enviar' }).click()
  await expect(spanish.page.locator('.chat-error')).toBeVisible()
  await capture(spanish.page, 'errors', 'out-of-allowance', 'Chat error when the monthly allowance is used up',
    'Set a one-cent enforced allowance, then send a message',
    'The error text is English inside the Spanish page.',
  )
  await admin.request.put('/admin/org-settings', {
    data: {
      monthly_allowance_cents: 0,
      mode: 'report_only',
      reminder_at_pct: orgSettings.reminder_at_pct ?? 80,
      grace_days: orgSettings.grace_days ?? 3,
      local_only: orgSettings.local_only ?? false,
    },
    headers: browserRequestHeaders(),
  })
  await spanish.context.close()

  // A guest's chat page.
  const guestContext = await browser.newContext({ baseURL: ORIGIN })
  const guestPage = await guestContext.newPage()
  await guestPage.goto('/signin')
  await guestPage
    .locator('details')
    .filter({ has: guestPage.locator('#signin-guest-code') })
    .locator('summary')
    .click()
  await expect(guestPage.locator('#signin-guest-code')).toBeVisible()
  await guestPage.locator('#signin-guest-code').fill('RIVERTON-GUEST-CODE')
  await capture(guestPage, 'auth', 'guest-code-option', 'Sign-in page with the guest code field open', 'Open /signin and expand the guest code section')
  await guestContext.close()

  await admin.context.close()
})
