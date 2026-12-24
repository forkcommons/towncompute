import { describe, expect, it } from 'vitest'
import {
  bytesToGb,
  expiryText,
  gbToBytes,
  peerLabel,
  cannotRun,
  helperName,
  restartNotice,
  validateFolderPath,
  validateNickname,
  validateThermalLimit,
} from './lucid'

describe('model memory in GB', () => {
  it('shows whole gigabytes and hides missing values', () => {
    expect(bytesToGb(53687091200)).toBe('50')
    expect(bytesToGb(null)).toBe('')
    expect(bytesToGb(0)).toBe('')
  })

  it('turns a typed GB value into bytes', () => {
    expect(gbToBytes('8')).toBe(8 * 1024 * 1024 * 1024)
    expect(gbToBytes('')).toBeNull()
    expect(gbToBytes('0')).toBeUndefined()
    expect(gbToBytes('8.5')).toBeUndefined()
    expect(gbToBytes('lots')).toBeUndefined()
  })
})

describe('validation messages', () => {
  it('requires a name and caps it at 80 characters', () => {
    expect(validateNickname('   ')).toBe('Type a name for this computer.')
    expect(validateNickname('Library desk 2')).toBeNull()
    expect(validateNickname('x'.repeat(81))).toContain('80')
  })

  it('requires a folder path', () => {
    expect(validateFolderPath('  ')).toBe('Type the folder path first.')
    expect(validateFolderPath('D:\\models')).toBeNull()
  })

  it('keeps the heat limit inside LUCID limits', () => {
    expect(validateThermalLimit('')).toBeNull()
    expect(validateThermalLimit('70')).toBeNull()
    expect(validateThermalLimit('39')).toContain('40 and 105')
    expect(validateThermalLimit('120')).toContain('40 and 105')
  })
})

describe('plain wording', () => {
  it('names a helper as the saved answers do', () => {
    expect(helperName('8hJk2LmN9pQr')).toBe('helper 8hJk2LmN')
  })

  it('says why a model cannot run', () => {
    expect(cannotRun({ fits_hardware: true })).toBeNull()
    expect(cannotRun({ fits_hardware: false })).toContain('too large')
    expect(cannotRun({ fits_hardware: false, blocked_by: 'gemma' })).toContain('gemma')
    expect(cannotRun({ fits_hardware: false, unreadable: true })).toContain('cannot read')
  })

  it('prefers a nickname over a long peer id', () => {
    expect(peerLabel({ peer_id: '12D3KooWTESTPEER', nickname: 'Library desk 2' })).toBe(
      'Library desk 2',
    )
    // A computer without a name is never shown by its peer id.
    expect(peerLabel({ peer_id: '12D3KooWTESTPEER' })).toBe('Unnamed computer')
  })

  it('says when a change needs a restart', () => {
    expect(restartNotice(true)).toContain('Restart needed')
    expect(restartNotice(false)).toBeNull()
    expect(restartNotice(undefined)).toBeNull()
  })

  it('describes how long an invitation lasts', () => {
    const now = new Date('2026-12-04T12:00:00Z')
    expect(expiryText('2026-12-04T12:15:00Z', now)).toContain('15 minutes')
    expect(expiryText('2026-12-04T14:00:00Z', now)).toContain('2 hours')
    expect(expiryText('2026-12-04T11:00:00Z', now)).toContain('expired')
  })
})
