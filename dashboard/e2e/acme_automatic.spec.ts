import { execFileSync } from 'node:child_process'
import { join } from 'node:path'
import {
  expect,
  request as playwrightRequest,
  test,
  type APIRequestContext,
} from '@playwright/test'
import { browserRequestHeaders } from './helpers'

/**
 * Part C: the Automatic certificate (Let's Encrypt) choice in Settings and the
 * setup wizard. The token is write-only: after a save the field is empty and
 * the settings API never returns it. The issue route is mocked so the test
 * never calls Let's Encrypt; the failure is shown in plain words.
 *
 * This file runs first, against the SAME database the rest of the suite uses.
 * Saving the wizard's Address step here used to point every later invite link
 * at 127.0.0.1:8090, so this spec takes a snapshot of the shared settings at
 * the start and puts all of them back in afterAll (also when a test fails).
 */

const TOKEN = 'hostinger-secret-token-c3'
const DOMAIN = 'hub.example.org'

const DASHBOARD_URL =
  process.env.TC_E2E_DASHBOARD_URL ?? 'http://127.0.0.1:5176'

test.describe.configure({ mode: 'serial' })

/** The settings this file may change, as they were when it started. */
type Snapshot = {
  step: number
  public_host: string | null
  public_port: number | null
  tls_mode: string | null
  tls_cert_path: string | null
  tls_key_path: string | null
  acme_domain: string | null
  acme_email: string | null
  acme_challenge: string
  acme_staging: boolean
  acme_dns_provider: string | null
  acme_dns_zone: string | null
  dns_token_set: boolean
}

let original: Snapshot
let snapshot: APIRequestContext

const PG_BIN = process.env.TOWNCOMPUTE_PG_BIN_DIR
const PSQL = PG_BIN
  ? join(PG_BIN, process.platform === 'win32' ? 'psql.exe' : 'psql')
  : 'psql'

/** A SQL literal: quoted and escaped, or NULL. */
function literal(value: string | null): string {
  return value === null ? 'NULL' : `'${value.replaceAll("'", "''")}'`
}

/** Run one statement against the throwaway test database. */
function sql(statement: string): void {
  const databaseUrl = process.env.TC_TEST_DATABASE_URL
  if (!databaseUrl) throw new Error('TC_TEST_DATABASE_URL is not set')
  execFileSync(PSQL, ['-v', 'ON_ERROR_STOP=1', '-d', databaseUrl, '-c', statement], {
    stdio: 'pipe',
    timeout: 20_000,
  })
}

test.beforeAll(async () => {
  // A request context of its own: beforeAll cannot use the test-scoped one.
  snapshot = await playwrightRequest.newContext({
    baseURL: DASHBOARD_URL,
    storageState: 'e2e/.auth/admin.json',
  })
  const setup = (await (await snapshot.get('/admin/setup')).json()) as Snapshot & {
    tls_mode: string | null
  }
  const acme = (await (
    await snapshot.get('/admin/https/acme/settings')
  ).json()) as {
    domain: string | null
    email: string | null
    challenge: string
    staging: boolean
    dns_provider: string | null
    dns_zone: string | null
    dns_token_set: boolean
  }
  original = {
    step: setup.step,
    public_host: setup.public_host,
    public_port: setup.public_port,
    tls_mode: setup.tls_mode,
    tls_cert_path: setup.tls_cert_path,
    tls_key_path: setup.tls_key_path,
    acme_domain: acme.domain,
    acme_email: acme.email,
    acme_challenge: acme.challenge,
    acme_staging: acme.staging,
    acme_dns_provider: acme.dns_provider,
    acme_dns_zone: acme.dns_zone,
    dns_token_set: acme.dns_token_set,
  }
})

test.afterAll(async () => {
  // Restore the shared row exactly, including the NULLs and the write-only
  // token, which the settings API cannot put back. If a token was already
  // saved before this file ran, it is left alone.
  const parts = [
    `setup_step = ${original.step}`,
    `public_host = ${literal(original.public_host)}`,
    `public_port = ${original.public_port === null ? 'NULL' : original.public_port}`,
    `tls_mode = ${literal(original.tls_mode)}`,
    `tls_cert_path = ${literal(original.tls_cert_path)}`,
    `tls_key_path = ${literal(original.tls_key_path)}`,
    `acme_domain = ${literal(original.acme_domain)}`,
    `acme_email = ${literal(original.acme_email)}`,
    `acme_challenge = ${literal(original.acme_challenge)}`,
    `acme_staging = ${original.acme_staging}`,
    `acme_dns_provider = ${literal(original.acme_dns_provider)}`,
    `acme_dns_zone = ${literal(original.acme_dns_zone)}`,
  ]
  if (!original.dns_token_set) {
    parts.push('acme_dns_token_ciphertext = NULL', 'acme_dns_token_nonce = NULL')
  }
  sql(`UPDATE org_settings SET ${parts.join(', ')}, updated_at = now() WHERE id`)
  await snapshot.dispose()
})

test('automatic certificate: fields, write-only token, plain result and phone layout', async ({
  page,
}) => {
  await page.goto('/settings')
  await expect(page.getByRole('heading', { name: 'HTTPS' })).toBeVisible()

  // The form fills itself from the hub first; typing before that is overwritten.
  const loaded = page.waitForResponse((response) => response.url().endsWith('/admin/https/acme/settings'))
  await page.getByRole('radio', { name: "Automatic certificate (Let's Encrypt)" }).check()
  await loaded

  // The fields appear, with DNS at Hostinger as the default challenge.
  await expect(page.locator('#acme-domain')).toBeVisible()
  await expect(page.locator('#acme-email')).toBeVisible()
  await expect(page.locator('#acme-challenge')).toHaveValue('dns-01')
  await expect(page.locator('#acme-token')).toBeVisible()
  await expect(page.getByTestId('acme-staging')).toBeChecked()

  await page.locator('#acme-domain').fill(DOMAIN)
  await page.locator('#acme-email').fill('clerk@example.org')
  await page.locator('#acme-token').fill(TOKEN)
  // The zone is filled from the address.
  await expect(page.locator('#acme-zone')).toHaveValue('example.org')

  await page.getByTestId('acme-save').click()
  await expect(page.getByTestId('acme-note')).toContainText('Saved')

  // The token field is empty after saving, and says one is saved.
  await expect(page.locator('#acme-token')).toHaveValue('')
  await expect(page.getByTestId('acme-token-saved')).toHaveText('Saved')

  // The API reports that a token is set, but never returns the token itself.
  const response = await page.request.get('/admin/https/acme/settings')
  expect(response.ok()).toBe(true)
  const text = await response.text()
  expect(text).not.toContain(TOKEN)
  expect(JSON.parse(text).dns_token_set).toBe(true)

  // "Get certificate now" shows the result in plain words. The route is
  // mocked: no test ever calls Let's Encrypt.
  await page.route('**/admin/https/acme/issue', (route) =>
    route.fulfill({
      status: 400,
      contentType: 'application/json',
      body: JSON.stringify({
        error:
          'The certificate could not be issued: the test server could not be reached.',
      }),
    }),
  )
  await page.getByTestId('acme-issue').click()
  await expect(page.getByTestId('acme-error')).toContainText(
    'TownCompute could not get a certificate yet.',
  )
  await expect(page.getByTestId('acme-error')).toContainText(
    'the test server could not be reached',
  )

  // A phone: every button in the Automatic form is full size, and nothing
  // scrolls sideways.
  await page.setViewportSize({ width: 375, height: 812 })
  const save = page.getByTestId('acme-save')
  const issue = page.getByTestId('acme-issue')
  for (const button of [save, issue]) {
    const box = await button.boundingBox()
    expect(box).not.toBeNull()
    expect(box!.width).toBeGreaterThan(280)
  }
  const sideways = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  )
  expect(sideways).toBeLessThanOrEqual(1)
})

test('wizard HTTPS step offers the automatic choice and its fields', async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 })

  // Open the HTTPS step without touching the Address step: pressing Continue
  // there would save a host and port for every later spec. The wizard resumes
  // at its saved step, so ask the API for step 3 and reload.
  const saved = await page.request.put('/admin/setup', {
    data: { step: 3 },
    headers: browserRequestHeaders(),
  })
  expect(saved.ok()).toBe(true)
  await page.goto('/setup')

  const heading = page.locator('#wizard-heading')
  await expect(heading).toHaveText('HTTPS')

  await page
    .getByRole('radio', { name: "Automatic certificate (Let's Encrypt)" })
    .check()
  await expect(page.locator('#acme-domain')).toBeVisible()
  await expect(page.locator('#acme-email')).toBeVisible()
  await expect(page.locator('#acme-token')).toBeVisible()
  await expect(page.locator('#acme-zone')).toBeVisible()
  await expect(page.getByTestId('acme-staging')).toBeChecked()
  await expect(
    page.getByRole('button', { name: 'Get certificate now' }),
  ).toBeVisible()
})
