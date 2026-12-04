import { describe, expect, it } from 'vitest'
import { MAX_REPORT_CHARS, reportProblemError } from './reportValidation'

describe('reportProblemError', () => {
  it('asks for a message when the box is empty or only spaces', () => {
    expect(reportProblemError('')).toBe('Please write what went wrong.')
    expect(reportProblemError('   \n\t')).toBe('Please write what went wrong.')
  })

  it('accepts a short message', () => {
    expect(reportProblemError('The Send button did nothing.')).toBeNull()
  })

  it('accepts exactly the longest allowed message', () => {
    expect(reportProblemError('x'.repeat(MAX_REPORT_CHARS))).toBeNull()
  })

  it('refuses a message one character too long', () => {
    expect(reportProblemError('x'.repeat(MAX_REPORT_CHARS + 1))).toBe(
      'Please keep the message under 2,000 characters.',
    )
  })

  it('measures the message without surrounding space', () => {
    expect(
      reportProblemError(`  ${'x'.repeat(MAX_REPORT_CHARS)}  `),
    ).toBeNull()
  })
})
