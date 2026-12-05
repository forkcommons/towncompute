import { describe, expect, it } from 'vitest'
import {
  AUDIT_ACTIONS,
  auditActionLabel,
  auditFilters,
  groupSecret,
  lockedUntil,
  validTwoStepCode,
} from './securityHelpers'

describe('two-step helpers', () => {
  it('accepts six digits with spaces or dashes', () => {
    expect(validTwoStepCode('123456')).toBe(true)
    expect(validTwoStepCode('123 456')).toBe(true)
    expect(validTwoStepCode('123-456')).toBe(true)
    expect(validTwoStepCode('12345')).toBe(false)
    expect(validTwoStepCode('1234567')).toBe(false)
    expect(validTwoStepCode('')).toBe(false)
  })

  it('accepts a recovery code, ignoring case and dashes', () => {
    expect(validTwoStepCode('abcd-efgh-jkmn')).toBe(true)
    expect(validTwoStepCode('ABCD EFGH JKMN')).toBe(true)
    expect(validTwoStepCode('abcd-efgh-jk')).toBe(false)
  })

  it('groups a secret four characters at a time', () => {
    expect(groupSecret('ABCDEFGHIJ')).toBe('ABCD EFGH IJ')
    expect(groupSecret('')).toBe('')
  })

  it('formats a lockout time in local hours and minutes', () => {
    const iso = new Date(2026, 11, 4, 14, 32).toISOString()
    expect(lockedUntil(iso)).toMatch(/14:32|2:32\s?PM/)
    expect(lockedUntil('not a date')).toBe('later')
  })
})

describe('staff activity helpers', () => {
  it('builds the same filters for the list and the CSV', () => {
    expect(auditFilters({ staffId: 's1', action: 'sign_in', page: 3 }, true)).toBe(
      'staff_id=s1&action=sign_in&page=3',
    )
    expect(auditFilters({ staffId: 's1', action: 'sign_in' }, false)).toBe(
      'staff_id=s1&action=sign_in',
    )
    expect(auditFilters({ page: 1 }, true)).toBe('')
  })

  it('labels every listed action and falls back to the raw name', () => {
    for (const entry of AUDIT_ACTIONS) {
      expect(auditActionLabel(entry.value)).toBe(entry.label)
    }
    expect(auditActionLabel('something_new')).toBe('something_new')
  })
})
