import { describe, expect, it } from 'vitest'
import {
  HELPER_DONE_TEXT,
  joinCodeProblem,
  looksLikeJoinCode,
  roleView,
} from './roleChoice'

describe('the join code box', () => {
  it('accepts a code shaped like a join code and ignores outer spaces', () => {
    expect(looksLikeJoinCode('tcjoin1.eyJhIjoiYiJ9-_Az09')).toBe(true)
    expect(looksLikeJoinCode('  tcjoin1.abc  ')).toBe(true)
  })

  it('refuses anything else', () => {
    for (const bad of [
      '',
      'tcjoin1.',
      'tcjoin2.abc',
      'lucid://join/abc',
      'tcjoin1.abc def',
      'tcjoin1.abc;rm',
      'tcjoin1.abc==',
      'tcjoin1.' + 'A'.repeat(4100),
    ]) {
      expect(looksLikeJoinCode(bad), bad).toBe(false)
    }
  })

  it('says what is wrong in plain words', () => {
    expect(joinCodeProblem('')).toMatch(/Paste the join code/)
    expect(joinCodeProblem('hello')).toMatch(/not a TownCompute join code/)
    expect(joinCodeProblem('tcjoin1.abc')).toBe('')
  })
})

describe('what the page shows after the request', () => {
  it('waits while the hub reports waiting or running', () => {
    expect(roleView({ state: 'waiting', message: '' }, 0).kind).toBe('working')
    expect(roleView({ state: 'running', message: '' }, 1).kind).toBe('working')
    expect(roleView(null, 2).kind).toBe('working')
  })

  it('shows the helper message when done, or when the hub page went away', () => {
    expect(roleView({ state: 'done', message: 'x' }, 0)).toEqual({
      kind: 'done',
      text: HELPER_DONE_TEXT,
    })
    expect(roleView(null, 3).kind).toBe('done')
  })

  it('shows an error from the computer as it is', () => {
    expect(roleView({ state: 'failed', message: 'It did not work.' }, 5)).toEqual({
      kind: 'failed',
      text: 'It did not work.',
    })
  })
})
