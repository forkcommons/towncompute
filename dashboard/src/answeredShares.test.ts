import { describe, expect, it } from 'vitest'
import { answerShares } from './answeredShares'
import type { DailyMetric } from './types'

const day = {
  served_by: { lucid: 3, overflow: 1 },
} as unknown as DailyMetric

describe('answerShares', () => {
  it('uses the split the hub sends', () => {
    const metric = {
      ...day,
      answered_by: { this_computer: 1, other_computer: 2, backup: 1, unknown: 0 },
    }
    expect(answerShares(metric)).toEqual({ here: 25, peer: 50, group: 0, backup: 25 })
  })

  it('shows no split for a day whose receipts are gone', () => {
    expect(answerShares({ ...day, answered_by: null })).toBeNull()
  })

  it('falls back to the totals for a hub that sends no split', () => {
    expect(answerShares(day)).toEqual({ here: 0, peer: 0, group: 75, backup: 25 })
  })
})
