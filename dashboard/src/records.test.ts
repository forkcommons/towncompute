import { describe, expect, it } from 'vitest'
import {
  actionLabel,
  deleteWarning,
  parseDays,
  goneSummary,
  goneWarning,
  lockSummary,
  retentionSummary,
} from './records'

describe('parseDays', () => {
  it('treats an empty field as no limit', () => {
    expect(parseDays('')).toBeNull()
    expect(parseDays('   ')).toBeNull()
  })

  it('accepts whole days of 1 or more', () => {
    expect(parseDays('1')).toBe(1)
    expect(parseDays(' 30 ')).toBe(30)
  })

  it('refuses zero, fractions and words', () => {
    expect(parseDays('0')).toBe('invalid')
    expect(parseDays('1.5')).toBe('invalid')
    expect(parseDays('-3')).toBe('invalid')
    expect(parseDays('thirty')).toBe('invalid')
  })
})

describe('lockSummary', () => {
  it('counts the people whose chats are not locked yet', () => {
    expect(lockSummary(0)).not.toMatch(/still have|still has/)
    expect(lockSummary(1)).toContain('1 person still has')
    expect(lockSummary(12)).toContain('12 people still have')
  })
})

describe('retentionSummary', () => {
  it('says when new chats are not saved', () => {
    expect(retentionSummary(false, 30)).toMatch(/not saved/)
  })

  it('says chats are kept until deleted when there is no limit', () => {
    expect(retentionSummary(true, null)).toMatch(/until a person deletes/)
  })

  it('names the day limit', () => {
    expect(retentionSummary(true, 1)).toContain('after 1 day with no new question.')
    expect(retentionSummary(true, 30)).toContain('after 30 days with no new question.')
  })
})

describe('deleteWarning', () => {
  it('counts chats and messages and says receipts are kept', () => {
    const warning = deleteWarning({ chats: 1, messages: 2 })
    expect(warning).toContain('1 chat')
    expect(warning).toContain('2 messages')
    expect(warning).toContain('Usage receipts are kept')
    expect(warning).toContain('cannot be undone')
  })
})

describe('actionLabel', () => {
  it('uses plain words for every action', () => {
    expect(actionLabel('retention_delete')).toBe('Retention deletion')
    expect(actionLabel('export')).toBe('Export')
    expect(actionLabel('delete_on_request')).toBe('Deleted on request')
    expect(actionLabel('invite_reset')).toBe('Invite password reset')
    expect(actionLabel('start_over')).toBe('Person started over')
    expect(actionLabel('delete_unlocked')).toBe('Unlocked chats deleted')
    expect(actionLabel('staff_removed')).toBe('Staff member removed')
    expect(actionLabel('member_removed')).toBe('Member removed')
  })
})

describe('goneSummary and goneWarning', () => {
  it('names the people and chats, and says it cannot be undone', () => {
    expect(goneSummary(0, 0)).toBeNull()
    expect(goneSummary(1, 2)).toContain('1 person who can no longer sign in')
    expect(goneSummary(2, 1)).toContain('still have 1 chat without a lock')
    const warning = goneWarning(2, 3)
    expect(warning).toContain('3 chats of 2 people')
    expect(warning).toContain('cannot be undone')
    expect(warning).toContain('legal hold')
  })
})
