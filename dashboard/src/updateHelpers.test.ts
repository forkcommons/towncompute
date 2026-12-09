import { describe, expect, it } from 'vitest'
import {
  installInProgress,
  installProgressText,
  installWarning,
  lastCheckedText,
  updateNotice,
  updateStateText,
} from './updateHelpers'
import type { UpdateStatus } from './types'

const status = (overrides: Partial<UpdateStatus>): UpdateStatus => ({
  check_enabled: true,
  current_version: '0.1.0',
  source_url: 'https://example.test/releases/latest',
  last_checked_at: null,
  state: 'never',
  latest_version: null,
  notes_url: null,
  message: null,
  previous_version: null,
  can_go_back: false,
  rollback_supported: false,
  ...overrides,
})

describe('update state words', () => {
  it('says up to date, available and nothing published', () => {
    expect(updateStateText(status({ state: 'up_to_date' }))).toBe('Up to date')
    expect(
      updateStateText(status({ state: 'available', latest_version: '0.1.2' })),
    ).toBe('Version 0.1.2 is available')
    expect(updateStateText(status({ state: 'no_releases' }))).toBe(
      'No releases are published yet',
    )
    expect(updateStateText(status({ state: 'error' }))).toBe(
      'The update check did not finish',
    )
    expect(updateStateText(status({ state: 'never' }))).toBe('Not checked yet')
  })

  it('shows the small notice only when an update is available', () => {
    expect(
      updateNotice(status({ state: 'available', latest_version: '0.1.2' })),
    ).toBe('Update available: version 0.1.2')
    expect(updateNotice(status({ state: 'up_to_date' }))).toBeNull()
    expect(
      updateNotice(
        status({ state: 'available', latest_version: '0.1.2', check_enabled: false }),
      ),
    ).toBeNull()
  })

  it('warns exactly what happens to chats during an install', () => {
    expect(installWarning()).toContain('stop for about a minute')
    expect(installWarning()).toContain('chats in progress will stop')
  })

  it('formats a saved check time or says not checked', () => {
    expect(lastCheckedText(null)).toBe('Not checked yet')
    expect(lastCheckedText('not a date')).toBe('Not checked yet')
    expect(lastCheckedText('2026-12-05T09:00:00Z')).toMatch(/^Checked /)
  })
})

describe('install progress', () => {
  it('says nothing without a progress record', () => {
    expect(installProgressText(status({}))).toBeNull()
    expect(installInProgress(status({}))).toBe(false)
  })

  it('shows a running or failed install', () => {
    const running = status({
      install_progress: { state: 'running', message: 'Installing version 0.1.3.', version: '0.1.3' },
    })
    expect(installProgressText(running)).toBe('Installing version 0.1.3.')
    expect(installInProgress(running)).toBe(true)
    const failed = status({
      install_progress: { state: 'failed', message: 'Nothing was installed.', version: '0.1.3' },
    })
    expect(installProgressText(failed)).toBe('Nothing was installed.')
    expect(installInProgress(failed)).toBe(false)
  })

  it('shows a finished install only when the running version matches', () => {
    const done = {
      state: 'done' as const,
      message: 'TownCompute 0.1.3 is installed.',
      version: '0.1.3',
    }
    expect(installProgressText(status({ current_version: '0.1.3', install_progress: done }))).toBe(
      'TownCompute 0.1.3 is installed.',
    )
    expect(installProgressText(status({ current_version: '0.1.2', install_progress: done }))).toBeNull()
  })
})
