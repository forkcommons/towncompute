import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { createServer, type Server } from 'node:http'
import type { AddressInfo } from 'node:net'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { gunzipSync } from 'node:zlib'
import { expect, test, type Page } from '@playwright/test'
import { freshStaff } from './helpers'
import { screens } from './screens'

/**
 * Plan step 5 operator tools: Settings > Updates, Settings > Support and the
 * installer hardware check on "Your computers".
 *
 * The service reads the release address from `org_settings`, like
 * service/tests/operator_tools.rs does, so this spec points a throwaway
 * database at a fake release server it starts itself.
 */

const LOG_DIR = screens('e2e')
const SCREENSHOT_DIR = `${LOG_DIR}/screens`
const DASHBOARD_DATA_DIR = fileURLToPath(new URL('../data', import.meta.url))
const HARDWARE_FILE = join(DASHBOARD_DATA_DIR, 'hardware-check.json')
const UPDATES_DIR = join(DASHBOARD_DATA_DIR, 'updates')

type ReleaseMode = 'up_to_date' | 'available' | 'no_releases' | 'bad_checksum'

const INSTALLER_NAME =
  process.platform === 'win32'
    ? 'TownCompute-Setup.exe'
    : process.platform === 'darwin'
      ? 'TownCompute.pkg'
      : 'towncompute.deb'
const INSTALLER = Buffer.from('pretend installer bytes for the e2e test')
const GOOD_SUM = createHash('sha256').update(INSTALLER).digest('hex')

let mode: ReleaseMode = 'up_to_date'
let releaseServer: Server
let baseUrl = ''

/** Point the throwaway database at this spec's fake release server. */
function setSourceUrl(url: string | null): void {
  const databaseUrl =
    process.env.TC_TEST_DATABASE_URL ?? process.env.TEST_DATABASE_URL
  if (!databaseUrl) throw new Error('TC_TEST_DATABASE_URL is not set')
  const binDir = process.env.TOWNCOMPUTE_PG_BIN_DIR
  const psql = binDir
    ? join(binDir, process.platform === 'win32' ? 'psql.exe' : 'psql')
    : 'psql'
  execFileSync(
    psql,
    [
      databaseUrl,
      '-v',
      'ON_ERROR_STOP=1',
      '-c',
      `UPDATE org_settings SET updates_source_url = ${url === null ? 'NULL' : `'${url}'`}`,
    ],
    { stdio: 'pipe', timeout: 20_000 },
  )
}

function releaseJson(): string {
  if (mode === 'no_releases') return ''
  const newest = mode === 'up_to_date' ? 'v0.0.1' : 'v9.9.9'
  return JSON.stringify({
    tag_name: newest,
    name: `TownCompute ${newest}`,
    html_url: `${baseUrl}/notes`,
    body: 'Test release notes',
    assets:
      mode === 'up_to_date'
        ? []
        : [
            {
              name: INSTALLER_NAME,
              browser_download_url: `${baseUrl}/files/${INSTALLER_NAME}`,
            },
            {
              name: 'SHA256SUMS',
              browser_download_url: `${baseUrl}/files/SHA256SUMS`,
            },
          ],
  })
}

const sumsFor = (hash: string) => `${hash}  ${INSTALLER_NAME}\n`

test.describe.configure({ mode: 'serial' })

test.beforeAll(async () => {
  mkdirSync(SCREENSHOT_DIR, { recursive: true })
  releaseServer = createServer((request, response) => {
    const path = request.url ?? '/'
    if (path === '/releases/latest') {
      if (mode === 'no_releases') {
        response.writeHead(404).end()
        return
      }
      response
        .writeHead(200, { 'content-type': 'application/json' })
        .end(releaseJson())
      return
    }
    if (path === '/notes') {
      response
        .writeHead(200, { 'content-type': 'text/html' })
        .end('<h1>TownCompute release notes</h1>')
      return
    }
    if (path === `/files/${INSTALLER_NAME}`) {
      response
        .writeHead(200, { 'content-type': 'application/octet-stream' })
        .end(INSTALLER)
      return
    }
    if (path === '/files/SHA256SUMS') {
      const hash = mode === 'bad_checksum' ? '0'.repeat(64) : GOOD_SUM
      response
        .writeHead(200, { 'content-type': 'text/plain' })
        .end(sumsFor(hash))
      return
    }
    response.writeHead(404).end()
  })
  await new Promise<void>((resolve, reject) => {
    releaseServer.once('error', reject)
    releaseServer.listen(0, '127.0.0.1', resolve)
  })
  const address = releaseServer.address() as AddressInfo
  baseUrl = `http://127.0.0.1:${address.port}`
  setSourceUrl(`${baseUrl}/releases/latest`)
})

test.afterAll(async () => {
  // Clear the release address first, so the scheduler cannot begin a new
  // fetch while the fake server stops and its files are removed.
  try {
    setSourceUrl(null)
    // server.close() waits for open keep-alive sockets, so drop them first or
    // the hook can hang until its timeout.
    if (releaseServer) {
      releaseServer.closeAllConnections()
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, 10_000)
        releaseServer.close(() => {
          clearTimeout(timer)
          resolve()
        })
      })
    }
  } finally {
    // A scheduler already mid-write can still hold a file on Windows, so
    // retry briefly, and leave anything this spec did not create alone.
    try {
      setSourceUrl(null)
    } finally {
      rmSync(HARDWARE_FILE, { force: true, maxRetries: 5, retryDelay: 200 })
      rmSync(UPDATES_DIR, {
        recursive: true,
        force: true,
        maxRetries: 5,
        retryDelay: 200,
      })
    }
  }
})

/** A tiny tar reader for the ustar entries the service writes. */
function tarEntries(tar: Buffer): Map<string, Buffer> {
  const entries = new Map<string, Buffer>()
  let offset = 0
  while (offset + 512 <= tar.length) {
    const header = tar.subarray(offset, offset + 512)
    if (header.every((byte) => byte === 0)) break
    const nameEnd = header.subarray(0, 100).indexOf(0)
    const name = header
      .subarray(0, nameEnd === -1 ? 100 : nameEnd)
      .toString('utf8')
    const sizeText = header
      .subarray(124, 136)
      .toString('utf8')
      .replace(/\0/g, '')
      .trim()
    const size = Number.parseInt(sizeText, 8) || 0
    offset += 512
    entries.set(name, tar.subarray(offset, offset + size))
    offset += size
    offset += (512 - (size % 512)) % 512
  }
  return entries
}

function updatesSection(page: Page) {
  return page.getByTestId('updates-settings')
}

test('updates: up to date, a newer release with notes, a checked download, and the install warning', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/settings')
  const card = updatesSection(page)
  await expect(card).toBeVisible()
  await expect(card.getByRole('heading', { name: 'Updates' })).toBeVisible()

  // An older release: nothing to do.
  mode = 'up_to_date'
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-state')).toContainText('Up to date')

  // A newer release: its version and release notes link.
  mode = 'available'
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-state')).toContainText(
    'Version 9.9.9 is available',
  )

  // The menu link follows each check at once, without a page reload.
  const menuLink = page.getByTestId('update-notice')
  await expect(menuLink).toHaveText('Update available: version 9.9.9')
  mode = 'up_to_date'
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-state')).toContainText('Up to date')
  await expect(menuLink).toHaveCount(0)
  mode = 'available'
  await card.getByTestId('update-check').click()
  await expect(menuLink).toHaveText('Update available: version 9.9.9')

  const notes = card.getByRole('link', { name: 'Release notes' })
  await expect(notes).toHaveAttribute('href', `${baseUrl}/notes`)
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/updates-desktop.png`,
    fullPage: true,
  })

  // Download checks SHA256SUMS and reports the plain success sentence.
  await card.getByTestId('update-download').click()
  await expect(card.getByTestId('update-note')).toContainText(
    `${INSTALLER_NAME} is downloaded and checked.`,
  )

  // Install is not pressed: only its warning is read, then cancelled.
  await card.getByTestId('update-install').click()
  const dialog = page.getByRole('dialog', { name: 'Install the update?' })
  await expect(dialog).toBeVisible()
  await expect(dialog).toContainText(
    'TownCompute will stop for about a minute',
  )
  await dialog.getByRole('button', { name: 'Cancel' }).click()
  await expect(dialog).toBeHidden()
})

test('updates: an open page follows the hourly refresh of the menu link', async ({
  page,
}) => {
  await page.clock.install()
  mode = 'up_to_date'
  await page.goto('/settings')
  const card = updatesSection(page)
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-note')).toHaveText('Up to date')

  // The daily check on the hub finds a release while the page stays open.
  await page.route('**/admin/updates', async (route) => {
    const response = await route.fetch()
    await route.fulfill({
      json: {
        ...(await response.json()),
        state: 'available',
        latest_version: '9.9.9',
      },
    })
  })
  await page.clock.fastForward('01:00:01')
  await expect(page.getByTestId('update-notice')).toHaveText(
    'Update available: version 9.9.9',
  )
  await expect(card.getByTestId('update-state')).toContainText(
    'Version 9.9.9 is available',
  )
  await expect(card.getByTestId('update-note')).toHaveText(
    'Version 9.9.9 is available',
  )
})

for (const [state, command] of [
  ['starting', null],
  ['manual', 'sudo dpkg -i "towncompute.deb"'],
] as const) {
  test(`updates: an open page follows the restart after "${state}"`, async ({
    page,
  }) => {
    await page.clock.install()
    mode = 'available'
    await page.goto('/settings')
    const card = updatesSection(page)
    await card.getByTestId('update-check').click()
    await card.getByTestId('update-download').click()
    await expect(card.getByTestId('update-note')).toContainText('downloaded')

    // Nothing is installed: the answers of the hub are made up from here on.
    await page.route('**/admin/updates/install', (route) =>
      route.fulfill({
        json: { state, message: 'TownCompute will stop.', command },
      }),
    )
    let hub: 'old' | 'down' | 'new' = 'old'
    await page.route('**/admin/updates', async (route) => {
      if (hub === 'down') return route.abort()
      const response = await route.fetch()
      const saved = await response.json()
      await route.fulfill({
        json:
          hub === 'old'
            ? saved
            : { ...saved, current_version: '9.9.9', state: 'up_to_date' },
      })
    })
    await card.getByTestId('update-install').click()
    await page.getByTestId('update-install-confirm').click()
    await expect(card.getByTestId('update-note')).toHaveText(
      'TownCompute will stop.',
    )
    await expect(card.getByTestId('update-command')).toHaveCount(command ? 1 : 0)

    // The old version still answers, then nothing does: the page keeps asking.
    await page.clock.fastForward(6_000)
    await expect(card.getByTestId('update-note')).toHaveText(
      'TownCompute will stop.',
    )
    hub = 'down'
    await page.clock.fastForward(6_000)
    hub = 'new'
    await page.clock.fastForward(6_000)
    await expect(card.getByTestId('update-state')).toContainText('Up to date')
    await expect(card.getByTestId('update-state')).toContainText(
      'TownCompute 9.9.9',
    )
    await expect(card.getByTestId('update-note')).toHaveText(
      'TownCompute now runs version 9.9.9.',
    )
    await expect(card.getByTestId('update-command')).toHaveCount(0)
    await expect(card.getByTestId('update-install')).toBeDisabled()
    await expect(page.getByTestId('update-notice')).toHaveCount(0)
  })
}

test('updates: no published releases is a plain sentence', async ({ page }) => {
  mode = 'no_releases'
  await page.goto('/settings')
  const card = updatesSection(page)
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-state')).toContainText(
    'No releases are published yet',
  )
})

test('updates: a bad checksum shows a plain error and keeps nothing', async ({
  page,
}) => {
  // Start empty so the assertion below is about this download only.
  rmSync(UPDATES_DIR, { recursive: true, force: true })
  mode = 'bad_checksum'
  await page.goto('/settings')
  const card = updatesSection(page)
  await card.getByTestId('update-check').click()
  await expect(card.getByTestId('update-state')).toContainText(
    'Version 9.9.9 is available',
  )
  await card.getByTestId('update-download').click()
  await expect(card.locator('.form-error')).toContainText('checksum')
  expect(existsSync(join(UPDATES_DIR, INSTALLER_NAME))).toBe(false)
})

test('support: the bundle downloads with README.txt and version.txt inside', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/settings')
  const card = page.getByTestId('support-settings')
  await expect(card.getByRole('heading', { name: 'Support' })).toBeVisible()
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/support-desktop.png`,
    fullPage: true,
  })

  const downloadPromise = page.waitForEvent('download')
  await card.getByTestId('support-download').click()
  const download = await downloadPromise
  expect(download.suggestedFilename()).toMatch(/\.tar\.gz$/)
  const saved = join(LOG_DIR, 'towncompute-support.tar.gz')
  await download.saveAs(saved)
  await expect(card.getByTestId('support-note')).toContainText(
    'The support bundle is downloaded.',
  )

  const entries = tarEntries(gunzipSync(readFileSync(saved)))
  expect([...entries.keys()]).toEqual(
    expect.arrayContaining(['README.txt', 'version.txt']),
  )
  expect(entries.get('README.txt')?.toString('utf8')).toContain(
    'What was removed',
  )
})

test('hardware: the installer check shows its role and advice, and a plain note when missing', async ({
  page,
}) => {
  mkdirSync(DASHBOARD_DATA_DIR, { recursive: true })
  writeFileSync(
    HARDWARE_FILE,
    JSON.stringify({
      generated_at: '2026-12-05T10:00:00Z',
      total_memory_bytes: 34359738368,
      graphics_devices: ['NVIDIA GeForce RTX 5070 Ti'],
      graphics_text: 'NVIDIA GeForce RTX 5070 Ti, 16771973120 bytes',
      advice: ['This computer can run a large model well.'],
      role: 'Good main hub',
    }),
  )

  await page.setViewportSize({ width: 1440, height: 900 })
  await page.goto('/machines')
  await expect(
    page.getByRole('heading', { name: 'Your computers' }),
  ).toBeVisible()
  const check = page.getByTestId('hardware-check')
  await expect(check).toBeVisible()
  await expect(check).toContainText('Good main hub')
  await expect(check).toContainText('This computer can run a large model well.')
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/hardware-desktop.png`,
    fullPage: true,
  })
  await page.setViewportSize({ width: 390, height: 844 })
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/hardware-phone.png`,
    fullPage: true,
  })

  // No installer check yet: a plain sentence, not a blank card.
  rmSync(HARDWARE_FILE, { force: true })
  await page.reload()
  await expect(page.getByTestId('hardware-check-missing')).toContainText(
    'No hardware check has been saved on this computer yet',
  )
  await expect(page.getByTestId('hardware-check')).toHaveCount(0)
})

test('a non-admin staff member has no Settings, Updates or Support', async ({
  page,
  browser,
}) => {
  const staff = await freshStaff(browser, page, 'ops')
  try {
    await staff.page.goto('/settings')
    await expect(staff.page).toHaveURL(/\/activity$/)
    await expect(
      staff.page.getByRole('heading', { name: 'Updates' }),
    ).toHaveCount(0)
    await expect(
      staff.page.getByRole('heading', { name: 'Support' }),
    ).toHaveCount(0)
    await expect(
      staff.page.getByRole('link', { name: 'Settings' }),
    ).toHaveCount(0)
  } finally {
    await staff.page.context().close()
  }
})

test('phone: the Updates and Support screens fit and have full-size buttons', async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 })
  await page.goto('/settings')
  const updates = updatesSection(page)
  await expect(updates).toBeVisible()

  await updates.getByTestId('update-check').scrollIntoViewIfNeeded()
  const width = await page.evaluate(() => ({
    scroll: document.documentElement.scrollWidth,
    client: document.documentElement.clientWidth,
  }))
  expect(width.scroll).toBeLessThanOrEqual(width.client + 1)

  for (const id of ['update-check', 'update-download', 'update-install']) {
    const button = updates.getByTestId(id)
    await button.scrollIntoViewIfNeeded()
    const box = await button.boundingBox()
    expect(box?.height ?? 0, `${id} height`).toBeGreaterThanOrEqual(44)
  }
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/updates-phone.png`,
    fullPage: true,
  })

  const support = page.getByTestId('support-settings')
  await support.scrollIntoViewIfNeeded()
  await expect(support.getByRole('heading', { name: 'Support' })).toBeVisible()
  const supportBox = await support.getByTestId('support-download').boundingBox()
  expect(supportBox?.height ?? 0, 'support-download height').toBeGreaterThanOrEqual(
    44,
  )
  const supportWidth = await page.evaluate(() => ({
    scroll: document.documentElement.scrollWidth,
    client: document.documentElement.clientWidth,
  }))
  expect(supportWidth.scroll).toBeLessThanOrEqual(supportWidth.client + 1)
  await page.screenshot({
    path: `${SCREENSHOT_DIR}/support-phone.png`,
    fullPage: true,
  })
})
