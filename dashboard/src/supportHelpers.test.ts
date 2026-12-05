import { describe, expect, it } from 'vitest'
import { bundleFileName, SUPPORT_INCLUDES, SUPPORT_REMOVED } from './supportHelpers'

describe('support bundle', () => {
  it('takes the file name from the service header', () => {
    expect(
      bundleFileName('attachment; filename="towncompute-support-20261205.tar.gz"'),
    ).toBe('towncompute-support-20261205.tar.gz')
    expect(bundleFileName('attachment; filename=support.tar.gz')).toBe(
      'support.tar.gz',
    )
  })

  it('falls back to a plain name', () => {
    expect(bundleFileName(null)).toBe('towncompute-support.tar.gz')
    expect(bundleFileName('')).toBe('towncompute-support.tar.gz')
  })

  it('tells staff what is inside and what is removed', () => {
    expect(SUPPORT_INCLUDES.length).toBeGreaterThan(3)
    expect(SUPPORT_INCLUDES.join(' ')).toContain('hardware check')
    expect(SUPPORT_REMOVED.join(' ')).toContain('Passwords')
    expect(SUPPORT_REMOVED.join(' ')).toContain('Chats')
  })
})
