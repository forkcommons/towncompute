import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { ADMIN } from './helpers'
import { screens } from './screens'

const SCREENS = screens('r3d/screens')

test.describe.configure({ mode: 'serial' })
test.setTimeout(300_000)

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

async function noAxeProblems(page: Page, screen: string) {
  expect(await seriousViolations(page), `accessibility on ${screen}`).toEqual([])
}

async function shot(page: Page, name: string) {
  await page.screenshot({ path: `${SCREENS}/${name}.png`, fullPage: true })
}

/** The wizard's visible step, from the heading. */
async function expectStep(page: Page, title: string) {
  await expect(page.getByRole('heading', { name: title, exact: true })).toBeVisible()
}

test('wizard_full_path: the first three steps, ending on the AI model step', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/setup')
  await expectStep(page, 'Address')

  // Step 1 is the organization and admin that first-run setup already made.
  await page.getByRole('button', { name: 'Back' }).click()
  await expectStep(page, 'Organization and admin')
  await noAxeProblems(page, 'step 1')
  await shot(page, 'wizard-step1-1440')
  await page.getByRole('button', { name: 'Continue' }).click()

  // Step 2: the address members type.
  await expectStep(page, 'Address')
  await expect(page.getByText('Suggestions from this computer')).toBeVisible()
  await page.locator('#wizard-host').fill('127.0.0.1')
  await page.getByText('Advanced', { exact: true }).click()
  await page.locator('#wizard-port').fill('8092')
  await noAxeProblems(page, 'step 2')
  await shot(page, 'wizard-step2-1440')
  await page.getByRole('button', { name: 'Continue' }).click()

  // Step 3: make a test certificate for that address.
  await expectStep(page, 'HTTPS')
  await page.getByRole('radio', { name: 'Make a test certificate' }).check()
  await page.getByRole('button', { name: 'Make a test certificate' }).click()
  await expect(page.getByText(/A test certificate now covers 127\.0\.0\.1/)).toBeVisible()
  await expect(
    page.getByText('Restart TownCompute to use the new settings.'),
  ).toBeVisible()
  await noAxeProblems(page, 'step 3')
  await shot(page, 'wizard-step3-1440')
  await page.getByRole('button', { name: 'Continue' }).click()
  await expectStep(page, 'AI model')
})

test('wizard_resume: signing in again lands on the saved step', async ({
  browser,
}) => {
  const context = await browser.newContext()
  const page = await context.newPage()
  await page.goto('/signin')
  await page.locator('#signin-email').fill(ADMIN.email)
  await page.locator('#signin-password').fill(ADMIN.password)
  await page.getByRole('button', { name: 'Sign in' }).click()
  await expect(page).toHaveURL(/\/setup$/)
  await expectStep(page, 'AI model')
  await expect(page.locator('.wizard-progress')).toContainText('Step 4 of 7')
  await context.close()
})

test('wizard_finish: model, test chat, quick-start sheet and done', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/setup')
  await expectStep(page, 'AI model')

  // Step 4: the pinned starter model is offered even without group peers.
  await expect(page.getByTestId('starter-models')).toContainText('IBM Granite 4.2 3B')

  // Choose the model that is already on this computer.
  const model = page.getByRole('radio', { name: /phi4-mini/ }).first()
  await expect(model).toBeVisible({ timeout: 60_000 })
  await model.check()
  await expect(
    page.getByText('Choose a model that is already on this computer.'),
  ).toHaveCount(0)
  await noAxeProblems(page, 'step 4')
  await shot(page, 'wizard-step4-1440')
  await page.getByRole('button', { name: 'Continue' }).click()

  // Step 5: one real question through the router.
  await expectStep(page, 'Test chat')
  await expect(
    page.getByText('The line under the answer says who answered.'),
  ).toBeVisible()

  // An answer from a backup provider is named, never called local.
  await page.route('**/admin/setup/test-chat', (route) =>
    route.fulfill({
      json: {
        answer: 'Hello from the backup.',
        model: 'cloud-model',
        served_by: 'Cloud helper',
        provider_kind: 'openai_compatible',
        routed_via: null,
        trust_label: null,
        receipt_verified: null,
        phase_receipt: null,
      },
    }),
  )
  await page.getByRole('button', { name: 'Send a test question' }).click()
  await expect(page.getByTestId('wizard-answered-by')).toHaveText(
    'Answered by: backup provider Cloud helper',
  )
  await page.unroute('**/admin/setup/test-chat')

  await page.getByRole('button', { name: 'Send a test question' }).click()
  await expect(
    page.getByText("Answered on: this organization's computers"),
  ).toBeVisible({ timeout: 150_000 })
  await noAxeProblems(page, 'step 5')
  await shot(page, 'wizard-step5-1440')
  await page.getByRole('button', { name: 'Continue' }).click()

  // Step 6: links to members and email, no copies of those screens.
  await expectStep(page, 'Members and email')
  await noAxeProblems(page, 'step 6')
  await shot(page, 'wizard-step6-1440')
  await page.getByRole('button', { name: 'Continue' }).click()

  // Step 7: the printable quick-start sheet.
  await expectStep(page, 'Done')
  await expect(page.locator('#quickstart')).toContainText(ADMIN.org)
  await expect(page.locator('#quickstart')).toContainText('https://127.0.0.1:8092')
  await page.locator('#wizard-contact').fill('The front desk, 555-0100')
  await expect(page.locator('#quickstart')).toContainText('The front desk, 555-0100')
  await noAxeProblems(page, 'step 7')
  await shot(page, 'wizard-step7-1440')
  await page.emulateMedia({ media: 'print' })
  await page.screenshot({ path: `${SCREENS}/wizard-quickstart-print.png`, fullPage: true })
  await page.emulateMedia({ media: 'screen' })

  await page.getByRole('button', { name: 'Finish setup' }).click()
  await expect(page).toHaveURL(/\/activity$/)
  await expect(page.getByRole('heading', { name: 'Activity' })).toBeVisible()
  await expect(page.locator('.setup-checklist')).toHaveCount(0)
})

test('wizard_mobile_360: every step fits a phone and passes axe', async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 740 })
  await page.goto('/setup')
  // A finished wizard reopens at step 1 for review.
  await expectStep(page, 'Organization and admin')
  await expect(page.getByText('Step 1 of 7: Organization and admin')).toBeVisible()
  await expect(page.locator('.wizard-steps')).toBeHidden()
  await noAxeProblems(page, 'step 1 at 360px')
  await shot(page, 'wizard-step1-360')
  await page.getByRole('button', { name: 'Continue' }).click()

  await expectStep(page, 'Address')
  await page.locator('#wizard-host').fill('127.0.0.1')
  await page.getByText('Advanced', { exact: true }).click()
  await page.locator('#wizard-port').fill('8092')
  await noAxeProblems(page, 'step 2 at 360px')
  await shot(page, 'wizard-step2-360')
  await page.getByRole('button', { name: 'Continue' }).click()

  await expectStep(page, 'HTTPS')
  await noAxeProblems(page, 'step 3 at 360px')
  await shot(page, 'wizard-step3-360')
  await page.getByRole('radio', { name: 'Not now' }).check()
  await page.getByRole('button', { name: 'Continue' }).click()

  await expectStep(page, 'AI model')
  await expect(page.getByRole('radio', { name: /phi4-mini/ }).first()).toBeVisible({
    timeout: 60_000,
  })
  await noAxeProblems(page, 'step 4 at 360px')
  await shot(page, 'wizard-step4-360')
  await page.getByRole('button', { name: 'Continue' }).click()

  await expectStep(page, 'Test chat')
  await noAxeProblems(page, 'step 5 at 360px')
  await shot(page, 'wizard-step5-360')
  await page.getByRole('button', { name: 'Skip for now' }).click()

  await expectStep(page, 'Members and email')
  await noAxeProblems(page, 'step 6 at 360px')
  await shot(page, 'wizard-step6-360')
  await page.getByRole('button', { name: 'Continue' }).click()

  await expectStep(page, 'Done')
  await noAxeProblems(page, 'step 7 at 360px')
  await shot(page, 'wizard-step7-360')
})
