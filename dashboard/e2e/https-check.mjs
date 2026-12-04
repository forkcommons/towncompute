// Real HTTPS check: load the dashboard over the service's own TLS using the
// test certificate the setup wizard made. Run after the Playwright suite:
//   node e2e/https-check.mjs
import { chromium } from '@playwright/test'

const url = process.env.TC_HTTPS_URL ?? 'https://127.0.0.1:8092/'
const screenshot = process.env.TC_HTTPS_SCREENSHOT ?? 'C:/dev/phase-logs/r3d/screens/https-signin.png'

const browser = await chromium.launch()
const context = await browser.newContext({ ignoreHTTPSErrors: true })
const page = await context.newPage()
try {
  const response = await page.goto(url, { waitUntil: 'domcontentloaded' })
  if (!response || !response.ok()) {
    throw new Error(`page did not load: ${response?.status()}`)
  }
  await page.getByRole('heading', { name: 'Sign in' }).waitFor({ timeout: 30_000 })
  await page.screenshot({ path: screenshot, fullPage: true })
  console.log(`HTTPS_OK ${url} -> ${page.url()}`)
} finally {
  await browser.close()
}
