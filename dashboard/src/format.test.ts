import { describe, expect, it } from 'vitest'
import { bytes } from './format'

describe('bytes', () => {
  it('shows small sizes in bytes', () => {
    expect(bytes(512)).toBe('512 bytes')
  })

  it('shows gigabytes with one decimal', () => {
    expect(bytes(2_491_874_624)).toBe('2.3 GB')
    expect(bytes(2_684_354_560)).toBe('2.5 GB')
  })

  it('shows larger sizes without a decimal', () => {
    expect(bytes(20_228_248_780_800)).toBe('18 TB')
  })

  it('shows a dash for a missing size', () => {
    expect(bytes(null)).toBe('—')
    expect(bytes(undefined)).toBe('—')
  })
})
