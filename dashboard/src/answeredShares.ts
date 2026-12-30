import type { DailyMetric } from './types'

/** How many of a day's answers came from where. `group` holds the answers that
 * came from here without saying by which computer. */
export interface AnswerCounts {
  here: number
  peer: number
  group: number
  backup: number
}

export function answerCounts(metric: DailyMetric): AnswerCounts {
  const split = metric.answered_by
  // `null`: the day's receipts are not all there any more, so no split is known.
  if (split === null) return { here: 0, peer: 0, group: 0, backup: 0 }
  if (split) {
    return { here: split.this_computer, peer: split.other_computer, group: split.unknown, backup: split.backup }
  }
  const total = Object.values(metric.served_by).reduce((sum, n) => sum + n, 0)
  // `lucid` covers this computer and every other computer here.
  const group = (metric.served_by['lucid'] ?? 0) + (metric.served_by['strata'] ?? 0)
  return { here: 0, peer: 0, group, backup: total - group }
}

export const ANSWER_LABELS: Record<keyof AnswerCounts, string> = {
  here: 'this computer',
  peer: 'another computer here',
  group: 'your computers',
  backup: 'backup service',
}

/** `null` when nothing was answered that day. */
export function answerShares(metric: DailyMetric): Record<keyof AnswerCounts, number> | null {
  const counts = answerCounts(metric)
  const total = counts.here + counts.peer + counts.group + counts.backup
  if (total === 0) return null
  const pct = (n: number) => Math.round((n / total) * 100)
  return { here: pct(counts.here), peer: pct(counts.peer), group: pct(counts.group), backup: pct(counts.backup) }
}
