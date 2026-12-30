import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Browser, type Page } from '@playwright/test'
import { acceptNotice, freshStaff } from './helpers'
import { screens } from './screens'

const SCREENS = screens('r2/screens')

test.describe.configure({ mode: 'serial' })
test.setTimeout(180_000)

const MEMBER = {
  name: 'Morgan Member',
  password: 'member-password-123',
}

function memberEmail(label: string): string {
  return `member-${label}-${Date.now()}@example.test`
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

/** Staff invite a member from the People page and return the invite link. */
async function inviteMember(adminPage: Page, email: string): Promise<string> {
  await adminPage.goto('/people')
  await adminPage.getByRole('button', { name: 'Add a member' }).click()
  await adminPage.locator('#member-invite-email').fill(email)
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
  await expect(
    page.getByRole('heading', { name: /^Join / }),
  ).toBeVisible()
  expect(
    await seriousViolations(page),
    'accessibility on accept-invite',
  ).toEqual([])
  await page.screenshot({ path: `${SCREENS}/accept-invite-1440.png` })
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/accept-invite-360.png` })
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.locator('#member-invite-name').fill(MEMBER.name)
  await page.locator('#member-invite-password').fill(MEMBER.password)
  await page.locator('#member-invite-confirm').fill(MEMBER.password)
  await page.getByRole('button', { name: 'Create my account' }).click()
  await acceptNotice(page)
  return page
}

test('member_invite_to_first_chat', async ({ page, browser }) => {
  const email = memberEmail('first')
  const link = await inviteMember(page, email)

  const memberPage = await acceptMember(browser, link)
  await expect(
    memberPage.getByRole('heading', { name: 'Ask anything' }),
  ).toBeVisible()
  await memberPage.screenshot({ path: `${SCREENS}/chat-empty-1440.png` })
  await memberPage.setViewportSize({ width: 360, height: 740 })
  await memberPage.screenshot({ path: `${SCREENS}/chat-empty-360.png` })
  await memberPage.setViewportSize({ width: 1440, height: 900 })

  const question =
    "Reply with exactly this markdown and nothing else:\n```js\nconsole.log('hello')\n```"
  await memberPage.locator('#chat-input').fill(question)
  await memberPage.getByRole('button', { name: 'Send' }).click()

  // The streamed answer arrives, with a receipt line under it.
  const codeBlock = memberPage.locator('.code-block')
  await expect(codeBlock).toBeVisible({ timeout: 150_000 })
  await expect(
    memberPage.getByText(/this organization's computers/),
  ).toBeVisible()
  await memberPage.screenshot({ path: `${SCREENS}/chat-reply-1440.png` })

  expect(await seriousViolations(memberPage), 'accessibility on chat').toEqual([])

  // The chat is listed after a reload, under a title from the first message.
  await memberPage.reload()
  await expect(memberPage.locator('.chat-list-item').first()).toBeVisible()
  await expect(memberPage.locator('.chat-list-item').first()).not.toHaveText(
    'New chat',
  )
  await memberPage.context().close()
})

test('member_cannot_open_dashboard', async ({ page, browser }) => {
  const email = memberEmail('nodash')
  const link = await inviteMember(page, email)
  const memberPage = await acceptMember(browser, link)

  await memberPage.goto('/activity')
  await expect(memberPage).toHaveURL(/\/chat$/)
  await memberPage.goto('/people')
  await expect(memberPage).toHaveURL(/\/chat$/)
  await memberPage.goto('/staff')
  await expect(memberPage).toHaveURL(/\/chat$/)

  // Signing out lands on the shared sign-in page, and signing in again goes
  // straight back to the chat.
  await memberPage.getByRole('button', { name: 'Sign out' }).click()
  await expect(memberPage).toHaveURL(/\/signin$/)
  await expect(
    memberPage.getByRole('heading', { level: 1 }),
  ).toBeVisible()
  expect(
    await seriousViolations(memberPage),
    'accessibility on sign-in',
  ).toEqual([])
  await memberPage.screenshot({ path: `${SCREENS}/sign-in-1440.png` })

  // The guest-code link on the sign-in page is typeable.
  await memberPage.getByText('I have a guest code').click()
  await memberPage.locator('#signin-guest-code').fill('example-code')
  await memberPage.getByRole('button', { name: 'Continue' }).click()
  await expect(memberPage).toHaveURL(/\/guest\/example-code$/)

  await memberPage.goto('/signin')
  await memberPage.locator('#signin-email').fill(email)
  await memberPage.locator('#signin-password').fill(MEMBER.password)
  await memberPage.getByRole('button', { name: 'Sign in' }).click()
  await expect(memberPage).toHaveURL(/\/chat$/)
  await memberPage.context().close()
})

test('staff_sees_dashboard_and_chat_link', async ({ page }) => {
  await page.goto('/activity')
  await expect(page.getByRole('heading', { name: 'Activity' })).toBeVisible()
  const chatLink = page.getByRole('link', { name: 'Open the chat' })
  await expect(chatLink).toBeVisible()
  await page.screenshot({ path: `${SCREENS}/staff-dashboard-chat-link-1440.png` })

  await chatLink.click()
  await expect(page).toHaveURL(/\/chat$/)
  await expect(page.getByRole('heading', { name: 'Ask anything' })).toBeVisible()
})

test('guest_code_to_chat', async ({ page, browser }) => {
  const inviter = await freshStaff(browser, page, 'r2-guest')
  await inviter.page.goto('/guests')
  await inviter.page.getByRole('button', { name: 'Make a guest invite' }).click()
  const link = await inviter.page.getByLabel('Guest invite link').inputValue()
  const code = link.split('/guest/')[1]

  const context = await browser.newContext()
  const guestPage = await context.newPage()
  await guestPage.goto(`/guest/${code}`)
  await guestPage.locator('#guest-name').fill('Guest Reader')
  await guestPage.locator('#guest-email').fill(`guest-${Date.now()}@example.test`)
  await guestPage.getByRole('button', { name: 'Start chatting' }).click()
  await acceptNotice(guestPage)
  await expect(
    guestPage.getByRole('heading', { name: 'Ask anything' }),
  ).toBeVisible()

  await guestPage.locator('#chat-input').fill('Say hello in three words.')
  await guestPage.getByRole('button', { name: 'Send' }).click()
  await expect(guestPage.locator('.message-assistant .markdown')).toBeVisible({
    timeout: 150_000,
  })
  await expect(
    guestPage.getByText(/this organization's computers/),
  ).toBeVisible()
  await context.close()
})

test('chat_mobile_360', async ({ page }) => {
  await page.goto('/chat')
  await expect(page.getByRole('heading', { name: 'Ask anything' })).toBeVisible()
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/chat-360.png` })

  // The chat list is a menu on a phone.
  const menu = page.getByRole('button', { name: 'Chats' })
  await expect(menu).toBeVisible()
  await menu.click()
  // Untitled chats from earlier specs are listed as "New chat" too.
  await page.getByRole('button', { name: 'New chat' }).first().click()

  await page.locator('#chat-input').fill('Say hello in two words.')
  await page.getByRole('button', { name: 'Send' }).click()
  await expect(page.locator('.message-assistant .markdown')).toBeVisible({
    timeout: 150_000,
  })
  await page.screenshot({ path: `${SCREENS}/chat-360-reply.png` })
})
