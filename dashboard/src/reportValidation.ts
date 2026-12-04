/** The longest problem report the service accepts. */
export const MAX_REPORT_CHARS = 2000

/**
 * A plain-language error for a report draft, or null when it can be sent.
 * The service checks the same rules; this keeps the dialog from sending a
 * request that can only be refused.
 */
export function reportProblemError(message: string): string | null {
  const trimmed = message.trim()
  if (!trimmed) return 'Please write what went wrong.'
  if (trimmed.length > MAX_REPORT_CHARS) {
    return 'Please keep the message under 2,000 characters.'
  }
  return null
}
