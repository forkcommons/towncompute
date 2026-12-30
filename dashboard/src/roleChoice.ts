// First-run choice: start a new hub, or make this computer a helper for an
// existing hub. These are the plain-word rules the setup page uses; the hub
// service checks the code again, and so does the root script that acts on it.

export const MAX_JOIN_CODE_LENGTH = 4096

export type RoleProgress = {
  state: 'waiting' | 'running' | 'done' | 'failed'
  message: string
}

/** The same shape rule as the service: "tcjoin1." then base64url, bounded. */
export function looksLikeJoinCode(text: string): boolean {
  const code = text.trim()
  if (code.length > MAX_JOIN_CODE_LENGTH) return false
  return /^tcjoin1\.[A-Za-z0-9_-]+$/.test(code)
}

export function joinCodeProblem(text: string): string {
  if (!text.trim()) return 'Paste the join code from the hub.'
  if (!looksLikeJoinCode(text)) {
    return 'That is not a TownCompute join code. It starts with tcjoin1. and has no spaces.'
  }
  return ''
}

export const HELPER_LOST_TEXT =
  'This page lost contact with this computer. That is normal while it changes over. To check that it worked, open "Your computers" on the main hub and see that this computer appears there.'

export type RoleView =
  | { kind: 'working'; text: string }
  | { kind: 'done'; text: string }
  | { kind: 'failed'; text: string }

export const HELPER_DONE_TEXT =
  'This computer is now a helper. You can close this page.'

/**
 * What to show after the request was accepted. `progress` is the last answer
 * from the hub (null when it had nothing yet), `lostContact` counts polls that
 * could not reach the hub page. Becoming a helper stops this page's own hub
 * service, so contact is lost when the change worked, but it is also lost
 * before the join has finished or failed: only "done" is success.
 */
export function roleView(
  progress: RoleProgress | null,
  lostContact: number,
): RoleView {
  if (progress?.state === 'failed') {
    return { kind: 'failed', text: progress.message }
  }
  if (progress?.state === 'done') {
    return { kind: 'done', text: HELPER_DONE_TEXT }
  }
  if (lostContact >= 3) {
    return { kind: 'working', text: HELPER_LOST_TEXT }
  }
  return { kind: 'working', text: 'Making this computer a helper. This can take a minute.' }
}
