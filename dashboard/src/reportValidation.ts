/** The longest problem report the service accepts. */
export const MAX_REPORT_CHARS = 2000

/** Why a report draft cannot be sent; the dialog translates it. */
export type ReportProblemDraftError = 'empty' | 'tooLong'

/**
 * A plain-language reason a report draft cannot be sent, or null when it can.
 * The service checks the same rules; this keeps the dialog from sending a
 * request that can only be refused.
 */
export function reportProblemError(
  message: string,
): ReportProblemDraftError | null {
  const trimmed = message.trim()
  if (!trimmed) return 'empty'
  if (trimmed.length > MAX_REPORT_CHARS) return 'tooLong'
  return null
}
