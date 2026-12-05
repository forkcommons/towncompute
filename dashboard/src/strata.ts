/** Small pure helpers for the Strata engine card and its settings form. */
import type { AiModel, StrataSettings, StrataStatus } from './types'

/** A plain line for the "AI engines" card: Running with the model, or not. */
export function engineLine(
  settings: StrataSettings | null,
  status: StrataStatus | null,
): string {
  if (!settings?.enabled) return 'Not set up'
  if (status?.running) {
    return status.model ? `Running (${status.model})` : 'Running'
  }
  return 'Not running'
}

/** The card's helper line under the engine name. */
export function engineHelp(
  settings: StrataSettings | null,
  status: StrataStatus | null,
): string {
  if (!settings?.enabled) {
    return 'Not set up. An admin can turn it on in Settings.'
  }
  if (status?.running) return 'Big models. One chat at a time.'
  return 'Start Strata on this computer, then press Check again.'
}

/** Only the big models Strata contributes to the member model chooser. */
export function bigModels<T extends Pick<AiModel, 'engine'>>(models: T[]): T[] {
  return models.filter((model) => model.engine === 'strata')
}

export interface StrataFormValues {
  base_url: string
  reasoning_budget_tokens: number
  stall_timeout_seconds: number
  queue_limit: number
}

/** The settings form accepts these ranges, the same the service enforces. */
export function strataFormValid(values: StrataFormValues): boolean {
  return (
    values.base_url.trim() !== '' &&
    Number.isInteger(values.reasoning_budget_tokens) &&
    values.reasoning_budget_tokens >= 0 &&
    values.reasoning_budget_tokens <= 16384 &&
    Number.isInteger(values.stall_timeout_seconds) &&
    values.stall_timeout_seconds >= 5 &&
    values.stall_timeout_seconds <= 900 &&
    Number.isInteger(values.queue_limit) &&
    values.queue_limit >= 0 &&
    values.queue_limit <= 32
  )
}
