import { describe, expect, it } from 'vitest'
import type { UpdateStatus } from './types'
import { updateNotice } from './updateHelpers'
import {
  onSharedUpdateStatus,
  sharedUpdateStatus,
  shareUpdateStatus,
} from './updateStatusStore'

const status = (overrides: Partial<UpdateStatus>): UpdateStatus => ({
  check_enabled: true,
  current_version: '0.1.12',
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

describe('shared update status', () => {
  it('tells the menu link about a new check, and stops when it is gone', () => {
    const seen: (string | null)[] = []
    const stop = onSharedUpdateStatus(() => {
      const shared = sharedUpdateStatus()
      seen.push(shared && updateNotice(shared))
    })
    shareUpdateStatus(status({ state: 'available', latest_version: '0.1.13' }))
    shareUpdateStatus(status({ state: 'up_to_date', latest_version: '0.1.12' }))
    stop()
    shareUpdateStatus(status({ state: 'available', latest_version: '0.1.14' }))
    expect(seen).toEqual(['Update available: version 0.1.13', null])
  })
})
