/** Pure helpers for the setup wizard: step list, address rules and the
 * quick-start sheet. Kept out of the component so they can be tested. */

export type TlsMode = 'cert' | 'self_signed' | 'none'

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

/** HTTPS is on for a real certificate and for the test certificate. */
export function httpsOn(mode: TlsMode | null): boolean {
  return mode === 'cert' || mode === 'self_signed'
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

/** Step 4 can move on only once the model members use is on this computer. */
export function canLeaveModelStep(memberModel: string | null, downloaded: string[]): boolean {
  if (!memberModel) return false
  const wanted = memberModel.replace(/:latest$/, '')
  return downloaded.some((name) => name.replace(/:latest$/, '') === wanted)
}
