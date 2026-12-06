import { execFileSync } from 'node:child_process'
import { mkdirSync } from 'node:fs'
import { join } from 'node:path'
import AxeBuilder from '@axe-core/playwright'
import { expect, test, type Page } from '@playwright/test'
import { screens } from './screens'

const SCREENS = screens('r3b/screens')

test.describe.configure({ mode: 'serial' })
test.setTimeout(240_000)

test.beforeAll(() => {
  mkdirSync(SCREENS, { recursive: true })
})

const PG_BIN = process.env.TOWNCOMPUTE_PG_BIN_DIR
const PSQL = PG_BIN
  ? join(PG_BIN, process.platform === 'win32' ? 'psql.exe' : 'psql')
  : 'psql'

/** Run one statement against the throwaway test database. */
function sql(statement: string): void {
  const databaseUrl = process.env.TC_TEST_DATABASE_URL
  if (!databaseUrl) throw new Error('TC_TEST_DATABASE_URL is not set')
  execFileSync(PSQL, ['-v', 'ON_ERROR_STOP=1', '-d', databaseUrl, '-c', statement], {
    stdio: 'pipe',
  })
}

function setLucidUrl(url: string): void {
  sql(`UPDATE org_settings SET lucid_base_url = '${url}' WHERE id`)
}

/** The AI address the throwaway database points at right now. */
function lucidUrl(): string {
  const databaseUrl = process.env.TC_TEST_DATABASE_URL
  if (!databaseUrl) throw new Error('TC_TEST_DATABASE_URL is not set')
  return execFileSync(
    PSQL,
    [
      '-v',
      'ON_ERROR_STOP=1',
      '-d',
      databaseUrl,
      '-tAc',
      'SELECT lucid_base_url FROM org_settings WHERE id',
    ],
    { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] },
  ).trim()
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

const PART_KEYS = [
  'database',
  'ai',
  'email',
  'disk',
  'backups',
  'https',
  'providers',
]

test('status_page_all_green_or_explained', async ({ page }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  await page.goto('/status')
  await expect(page.getByRole('heading', { name: 'System status' })).toBeVisible()

  const headline = page.getByTestId('status-headline')
  await expect(headline).toBeVisible({ timeout: 30_000 })
  await expect(headline).toContainText(
    /Everything is working|Something needs attention|There is a problem/,
  )

  // Every part is on the page with a plain message and a state.
  for (const key of PART_KEYS) {
    const card = page.getByTestId(`status-${key}`)
    await expect(card).toBeVisible()
    await expect(card.locator('.pill')).toContainText(
      /Working|Needs attention|Problem/,
    )
    await expect(card.locator('p').first()).not.toBeEmpty()
  }
  // The AI service (the stub here, the real engine when TC_REAL_LUCID is set)
  // and the database are working. Only the real engine is guaranteed to list
  // phi4-mini, so the model name is checked only in that run.
  await expect(page.getByTestId('status-database')).toContainText('Working')
  await expect(page.getByTestId('status-ai')).toContainText('Working')
  if (process.env.TC_REAL_LUCID === '1') {
    await expect(page.getByTestId('status-ai')).toContainText('phi4-mini')
  }

  expect(await seriousViolations(page), 'accessibility on System status').toEqual(
    [],
  )
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/status-1440.png`, fullPage: true })
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/status-360.png`, fullPage: true })
  expect(
    await seriousViolations(page),
    'accessibility on System status at 360',
  ).toEqual([])

  expect(consoleErrors).toEqual([])
})

test('status_bar_on_problem', async ({ page }) => {
  // Point the AI part at a dead port: the AI check becomes a problem.
  // Restore whatever the setup created (the stub here, the real engine when
  // TC_REAL_LUCID is set), not a hard-coded address.
  const originalUrl = lucidUrl()
  setLucidUrl('http://127.0.0.1:1/v1')
  try {
    await page.goto('/activity')
    const bar = page.locator('.health-bar')
    await expect(bar).toBeVisible({ timeout: 30_000 })
    await expect(bar).toContainText('There is a problem')
    await page.setViewportSize({ width: 1440, height: 900 })
    await page.screenshot({ path: `${SCREENS}/status-bar-1440.png` })

    await bar.click()
    await expect(page).toHaveURL(/\/status$/)
    await expect(page.getByTestId('status-ai')).toContainText('Problem')
    await expect(page.getByTestId('status-headline')).toContainText(
      'There is a problem',
    )
  } finally {
    setLucidUrl(originalUrl)
  }

  // Back at a fresh page, the bar is gone again.
  await page.goto('/activity')
  await expect(page.locator('.health-bar')).toHaveCount(0, { timeout: 30_000 })
})

test('backup_now_and_check', async ({ page }) => {
  const consoleErrors: string[] = []
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text())
  })
  page.on('pageerror', (error) => consoleErrors.push(error.message))

  const folder = join(SCREENS, '..', 'backups', `e2e-${Date.now()}`)
  await page.goto('/settings')
  await expect(page.getByRole('heading', { name: 'Settings' })).toBeVisible()
  await expect(
    page.getByRole('heading', { name: 'Backups', exact: true }),
  ).toBeVisible()

  await page.locator('#backup-folder').fill(folder)
  await page.getByRole('button', { name: 'Save backup settings' }).click()
  await expect(page.getByText('Backup settings saved.')).toBeVisible()

  const runButton = page.getByRole('button', { name: 'Back up now' })
  await expect(runButton).toBeEnabled({ timeout: 15_000 })
  await runButton.click()

  const row = page.locator('tbody tr').filter({ hasText: 'towncompute-' }).first()
  await expect(row).toContainText('Finished', { timeout: 120_000 })
  await expect(row).toContainText(/KB|MB|bytes/)

  await row.getByRole('button', { name: 'Check this backup' }).click()
  await expect(
    page.getByText(/This backup works: \d+ (person|people), \d+ (chat|chats)/),
  ).toBeVisible({ timeout: 120_000 })

  expect(
    await seriousViolations(page),
    'accessibility on Settings and Backups',
  ).toEqual([])
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.screenshot({ path: `${SCREENS}/backups-1440.png`, fullPage: true })
  await page.setViewportSize({ width: 360, height: 740 })
  await page.screenshot({ path: `${SCREENS}/backups-360.png`, fullPage: true })
  expect(
    await seriousViolations(page),
    'accessibility on Settings and Backups at 360',
  ).toEqual([])

  expect(consoleErrors).toEqual([])
})
