/** Pure helpers for the setup wizard: step list, address rules and the
 * quick-start sheet. Kept out of the component so they can be tested. */

export type TlsMode = 'cert' | 'self_signed' | 'none' | 'acme'

export const STEP_COUNT = 7

export const WIZARD_STEPS: { title: string; detail: string }[] = [
  { title: 'Organization and admin', detail: 'The organization and its first admin account.' },
  { title: 'Address', detail: 'The address members type to reach TownCompute.' },
  { title: 'HTTPS', detail: 'Keep what members type private on the way here.' },
  { title: 'AI model', detail: 'The model that answers members.' },
  { title: 'Test chat', detail: 'Ask one question and see the answer.' },
  { title: 'Members and email', detail: 'Optional: invite people and send emails.' },
  { title: 'Done', detail: 'A quick-start sheet to print for members.' },
]

/** What "Not now" really means: the network can still reach the hub. */
export const NO_HTTPS_WARNING =
  'Members on your network can connect, but without encryption: passwords and chats can be read by others on the network.'

/** HTTPS is on for a real certificate, the test certificate and automatic. */
export function httpsOn(mode: TlsMode | null): boolean {
  return mode === 'cert' || mode === 'self_signed' || mode === 'acme'
}

/** Step 2's starting port: 443 with HTTPS, otherwise 8090. */
export function defaultPort(mode: TlsMode | null): number {
  return httpsOn(mode) ? 443 : 8090
}

/** Strip a pasted scheme or trailing slash; return '' when the text is empty. */
export function cleanHost(raw: string): string {
  return raw
    .trim()
    .replace(/^https?:\/\//i, '')
    .replace(/\/+$/, '')
    .trim()
    .toLowerCase()
}

/** The DNS zone for an address: hub.example.org -> example.org. A two-part
 * address is already a zone. */
export function zoneFromDomain(raw: string): string {
  const host = cleanHost(raw)
  const parts = host.split('.').filter(Boolean)
  return parts.length > 2 ? parts.slice(1).join('.') : host
}

/** A plain-language problem with the address, or null when it looks usable. */
export function hostError(raw: string): string | null {
  const host = cleanHost(raw)
  if (!host) return 'Enter the address members will type.'
  if (/[\s/\\@:]/.test(host)) {
    return 'Use just the address, like ai.example.org, without a port or a path.'
  }
  return null
}

/** The address shown on the quick-start sheet. */
export function quickStartUrl(
  host: string,
  port: number | null,
  mode: TlsMode | null,
): string {
  const clean = cleanHost(host)
  if (!clean) return ''
  const https = httpsOn(mode)
  const scheme = https ? 'https' : 'http'
  const shownPort = port ?? defaultPort(mode)
  const hidePort = (https && shownPort === 443) || (!https && shownPort === 80)
  return hidePort ? `${scheme}://${clean}` : `${scheme}://${clean}:${shownPort}`
}

/** One plain line about a model: speed and answer quality. */
export function modelBlurb(sizeBytes: number | null): string {
  if (sizeBytes !== null && sizeBytes < 3 * 1024 ** 3) {
    return 'Fast, good for short questions.'
  }
  if (sizeBytes !== null && sizeBytes < 8 * 1024 ** 3) {
    return 'Fairly quick, with better answers.'
  }
  return 'Slower, better answers.'
}

/** A rough download time for a model of this size, in plain words. */
export function downloadEstimate(sizeBytes: number | null): string {
  if (sizeBytes === null || sizeBytes <= 0) return ''
  // About 10 MB a second is a normal home connection.
  const seconds = sizeBytes / (10 * 1024 * 1024)
  const minutes = Math.max(1, Math.round(seconds / 60))
  return minutes <= 1 ? 'about a minute' : `about ${minutes} minutes`
}

/** The smallest model that fits this computer, as the recommended one. */
export function recommendedModel(
  models: { id: string; size_bytes: number | null; fits_hardware: boolean }[],
): string | null {
  const fits = models.filter(
    (model) => model.fits_hardware && model.size_bytes !== null,
  )
  if (fits.length === 0) return null
  return fits.reduce((best, model) =>
    (model.size_bytes ?? Infinity) < (best.size_bytes ?? Infinity) ? model : best,
  ).id
}

/** Step 4 can move on only once the model members use is on this computer. */
export function canLeaveModelStep(memberModel: string | null, downloaded: string[]): boolean {
  if (!memberModel) return false
  const wanted = memberModel.replace(/:latest$/, '')
  return downloaded.some((name) => name.replace(/:latest$/, '') === wanted)
}
