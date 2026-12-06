import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'
import { createServer, type Server } from 'node:net'
import { acceptNotice, ADMIN } from './helpers'
import { screens } from './screens'

const SCREENS = screens('r3c/screens')

test.describe.configure({ mode: 'serial' })
test.setTimeout(240_000)

const MEMBER_PASSWORD = 'member-password-123'

function memberEmail(label: string): string {
  return `r3c-${label}-${Date.now()}@example.test`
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

async function acceptMember(browser: Browser, link: string): Promise<Page> {
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto(link)
  await page.locator('#member-invite-name').fill('Morgan Member')
  await page.locator('#member-invite-password').fill(MEMBER_PASSWORD)
  await page.locator('#member-invite-confirm').fill(MEMBER_PASSWORD)
  await page.getByRole('button', { name: 'Create my account' }).click()
  await acceptNotice(page)
  return page
}

async function ask(page: Page, text: string) {
  await page.locator('#chat-input').fill(text)
  await page.getByRole('button', { name: 'Send' }).click()
  await expect(page.locator('.message-assistant .markdown').last()).toBeVisible({
    timeout: 150_000,
  })
}

/** Pause or restore a member from their row on the People page. */
async function memberAction(
  adminPage: Page,
  email: string,
  action: 'Pause' | 'Restore',
) {
  await adminPage.goto('/people')
  const row = adminPage.locator('tbody tr').filter({ hasText: email })
  await expect(row).toBeVisible()
  await row.getByText('Actions', { exact: true }).click()
  await row.getByRole('button', { name: action, exact: true }).click()
  if (action === 'Pause') {
    await adminPage
      .getByRole('dialog')
      .getByRole('button', { name: 'Pause access' })
      .click()
  }
  await expect(row).toContainText(action === 'Pause' ? 'Paused' : 'Active')
}

test('people_page_single_add_button', async ({ page }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/people')
  await expect(page.getByRole('heading', { name: 'People' })).toBeVisible()

  // Exactly one way to add someone, and none of the old gateway buttons.
  await expect(page.getByRole('button', { name: 'Add a member' })).toHaveCount(1)
  await expect(page.getByRole('button', { name: 'Add person' })).toHaveCount(0)
  await expect(page.getByRole('button', { name: 'Make key' })).toHaveCount(0)
  await expect(
    page.getByRole('button', { name: 'Make API key for tools' }),
  ).toHaveCount(0)
  await expect(page.getByText('Show removed')).toBeVisible()

  // Tool keys are tucked into a collapsed, advanced section for admins.
  const advanced = page.getByTestId('advanced-keys')
  await expect(advanced).not.toHaveAttribute('open', '')
  await expect(advanced.getByRole('button', { name: 'Make tool key' })).toBeHidden()

  expect(await seriousViolations(page), 'accessibility on People').toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/people-1440.png` })
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/people-360.png` })
  expect(await seriousViolations(page), 'accessibility on People at 360').toEqual(
    [],
  )

  expect(consoleErrors).toEqual([])
})

test('member_balance_hidden_when_not_enforced', async ({ page, browser }) => {
  const email = memberEmail('balance')
  const link = await inviteMember(page, email, 'Balance Member')
  const memberPage = await acceptMember(browser, link)

  await expect(
    memberPage.getByRole('heading', { name: 'Ask anything' }),
  ).toBeVisible()

  // Report-only mode with no allowance: there is no balance to show.
  await expect(memberPage.getByText(/credits left this month/)).toHaveCount(0)

  // Member pages name the organization's AI; staff pages name the dashboard.
  await expect(memberPage).toHaveTitle(`${ADMIN.org} AI`)
  await page.goto('/activity')
  await expect(page).toHaveTitle(`${ADMIN.org}: staff`)

  await memberPage.setViewportSize({ width: 360, height: 740 })
  await memberPage.screenshot({ path: `${SCREENS}/chat-no-balance-360.png` })
  await memberPage.context().close()
})

test('member_balance_shows_credits_not_questions', async ({ page, browser }) => {
  const email = memberEmail('credits')
  const link = await inviteMember(page, email, 'Credit Member')

  // Enforce a monthly allowance so the balance is shown.
  await page.goto('/allowance')
  await page.locator('#org-allowance-cents').fill('5.00')
  await page.locator('#org-allowance-mode').selectOption('enforce')
  await page.getByRole('button', { name: 'Save settings' }).click()
  await expect(page.getByTestId('org-settings-status')).toBeVisible()

  const memberPage = await acceptMember(browser, link)
  await expect(
    memberPage.getByRole('heading', { name: 'Ask anything' }),
  ).toBeVisible()

  // The balance is credits (1 credit = 1 cent), not a count of questions.
  const balance = memberPage.locator('.chat-balance')
  await expect(balance).toContainText('500 credits left this month')
  await expect(balance).not.toContainText('asks')
  await expect(balance).toContainText('1 credit = 1 cent')

  await memberPage.setViewportSize({ width: 1440, height: 900 })
  await memberPage.screenshot({ path: `${SCREENS}/chat-balance-1440.png` })
  await memberPage.setViewportSize({ width: 360, height: 740 })
  await memberPage.screenshot({ path: `${SCREENS}/chat-balance-360.png` })
  await memberPage.context().close()

  // Put the organization back so the later tests start from no allowance.
  await page.goto('/allowance')
  await page.locator('#org-allowance-cents').fill('0.00')
  await page.locator('#org-allowance-mode').selectOption('report_only')
  await page.getByRole('button', { name: 'Save settings' }).click()
  await expect(page.getByTestId('org-settings-status')).toBeVisible()
})

test('staff_pauses_member_mid_session', async ({ page, browser }) => {
  const email = memberEmail('pause')
  const link = await inviteMember(page, email, 'Paused Member')
  const memberPage = await acceptMember(browser, link)

  await ask(memberPage, 'Say hello in two words.')
  await expect(
    memberPage.getByText(/this organization's computers/),
  ).toBeVisible()

  // Staff pause the member while their chat page is open.
  await memberAction(page, email, 'Pause')
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/people-paused-1440.png` })

  // The very next send is refused with the plain paused message.
  await memberPage.locator('#chat-input').fill('Are you still there?')
  await memberPage.getByRole('button', { name: 'Send' }).click()
  await expect(
    memberPage.getByText(/Your account is paused\. Please contact/),
  ).toBeVisible({ timeout: 15_000 })
  await memberPage.screenshot({ path: `${SCREENS}/chat-paused-1440.png` })

  // Restore lets them chat again.
  await memberAction(page, email, 'Restore')
  await memberPage.locator('#chat-input').fill('Say hello in three words.')
  await memberPage.getByRole('button', { name: 'Send' }).click()
  await expect(memberPage.locator('.message-assistant .markdown').last()).toBeVisible(
    { timeout: 150_000 },
  )
  await expect(
    memberPage.getByText(/Your account is paused\. Please contact/),
  ).toHaveCount(0)

  await memberPage.context().close()
})

// A tiny SMTP server: enough of ESMTP for lettre with no TLS and no auth.
interface FakeSmtp {
  port: number
  messages: string[]
  close: () => Promise<void>
}

async function startFakeSmtp(): Promise<FakeSmtp> {
  const messages: string[] = []
  const server: Server = createServer((socket) => {
    socket.setEncoding('utf8')
    socket.write('220 fake-smtp ready\r\n')
    let buffer = ''
    let inData = false
    let message = ''
    socket.on('data', (chunk: string) => {
      buffer += chunk
      let index = buffer.indexOf('\r\n')
      while (index >= 0) {
        const line = buffer.slice(0, index)
        buffer = buffer.slice(index + 2)
        if (inData) {
          if (line === '.') {
            messages.push(message)
            message = ''
            inData = false
            socket.write('250 OK queued\r\n')
          } else {
            message += `${line}\r\n`
          }
        } else {
          const upper = line.toUpperCase()
          if (upper.startsWith('EHLO') || upper.startsWith('HELO')) {
            socket.write('250-fake-smtp\r\n250 SIZE 10485760\r\n')
          } else if (upper.startsWith('MAIL FROM') || upper.startsWith('RCPT TO')) {
            socket.write('250 OK\r\n')
          } else if (upper === 'DATA') {
            inData = true
            socket.write('354 End data with <CR><LF>.<CR><LF>\r\n')
          } else if (upper === 'QUIT') {
            socket.write('221 Bye\r\n')
            socket.end()
          } else {
            socket.write('250 OK\r\n')
          }
        }
        index = buffer.indexOf('\r\n')
      }
    })
  })

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  if (!address || typeof address === 'string') throw new Error('no smtp port')
  return {
    port: address.port,
    messages,
    close: () => new Promise((resolve) => server.close(() => resolve())),
  }
}

test('email_settings_test_send', async ({ page }) => {
  const smtp = await startFakeSmtp()
  try {
    await page.goto('/settings')
    await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible()
    await expect(
      page.getByRole('heading', { name: 'Email', exact: true }),
    ).toBeVisible()

    await page.locator('#email-server').fill('127.0.0.1')
    await page.locator('#email-port').fill(String(smtp.port))
    await page.locator('#email-security').selectOption('none')
    await page.locator('#email-from').fill('ai@example.test')
    await page.locator('#email-from-name').fill(ADMIN.org)
    await page.getByRole('button', { name: 'Save email settings' }).click()
    await expect(page.getByText('Email settings saved.')).toBeVisible()

    expect(await seriousViolations(page), 'accessibility on Email settings').toEqual(
      [],
    )
    await page.setViewportSize({ width: 1440, height: 900 })
    await page.screenshot({ path: `${SCREENS}/email-settings-1440.png` })
    await page.setViewportSize({ width: 360, height: 740 })
    await page.screenshot({ path: `${SCREENS}/email-settings-360.png` })
    expect(
      await seriousViolations(page),
      'accessibility on Email settings at 360',
    ).toEqual([])

    await page.locator('#email-test-to').fill('admin@example.test')
    await page.getByRole('button', { name: 'Send a test email' }).click()
    await expect(page.getByText('Test email sent to admin@example.test.')).toBeVisible({
      timeout: 30_000,
    })

    await expect
      .poll(() => smtp.messages.length, { timeout: 30_000 })
      .toBeGreaterThan(0)
    expect(smtp.messages[0]).toContain('To: admin@example.test')
    expect(smtp.messages[0]).toContain('This is a test email')
  } finally {
    await smtp.close()
  }
})
