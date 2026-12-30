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

type Shares = Record<keyof AnswerCounts, string | null>

/**
 * Each source's share of a day's answers, as text that adds up to 100. A
 * source that answered at all is never rounded away: under one percent reads
 * "<1%", and no other source then reads 100%. `null` for a source that
 * answered nothing; `null` as a whole when nothing was answered.
 */
export function answerShares(metric: DailyMetric): Shares | null {
  const counts = answerCounts(metric)
  const keys = ['here', 'peer', 'group', 'backup'] as const
  const total = keys.reduce((sum, key) => sum + counts[key], 0)
  if (total === 0) return null
  const exact = (key: keyof AnswerCounts) => (counts[key] * 100) / total
  const small = keys.filter((key) => counts[key] > 0 && exact(key) < 1)
  const whole = keys.filter((key) => exact(key) >= 1)
  const smallSum = small.reduce((sum, key) => sum + exact(key), 0)
  const target = small.length > 0 ? Math.min(99, Math.round(100 - smallSum)) : 100
  const percent = new Map(whole.map((key) => [key, Math.floor(exact(key))]))
  const left = target - [...percent.values()].reduce((sum, n) => sum + n, 0)
  // The largest remainders get the points that rounding down left over.
  const byRemainder = [...whole].sort((x, y) => (exact(y) % 1) - (exact(x) % 1))
  for (const key of byRemainder.slice(0, Math.max(0, left))) {
    percent.set(key, (percent.get(key) ?? 0) + 1)
  }
  const text = (key: keyof AnswerCounts) =>
    counts[key] === 0 ? null : percent.has(key) ? `${percent.get(key)}%` : '<1%'
  return { here: text('here'), peer: text('peer'), group: text('group'), backup: text('backup') }
}
