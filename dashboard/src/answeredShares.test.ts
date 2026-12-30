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
    expect(answerShares(metric)).toEqual({ here: '25%', peer: '50%', group: null, backup: '25%' })
  })

  it('shows no split for a day whose receipts are gone', () => {
    expect(answerShares({ ...day, answered_by: null })).toBeNull()
  })

  it('never loses a use of a backup service to rounding', () => {
    const metric = {
      ...day,
      answered_by: { this_computer: 199, other_computer: 0, backup: 1, unknown: 0 },
    }
    expect(answerShares(metric)).toEqual({ here: '99%', peer: null, group: null, backup: '<1%' })
  })

  it('adds up to 100', () => {
    const metric = {
      ...day,
      answered_by: { this_computer: 1, other_computer: 1, backup: 1, unknown: 0 },
    }
    expect(answerShares(metric)).toEqual({ here: '34%', peer: '33%', group: null, backup: '33%' })
  })

  it('falls back to the totals for a hub that sends no split', () => {
    expect(answerShares(day)).toEqual({ here: null, peer: null, group: '75%', backup: '25%' })
  })
})
