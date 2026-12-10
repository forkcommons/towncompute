import { describe, expect, it } from 'vitest'
import { joinCodeFor, offersText, versionText } from './join'
import type { LucidInvitation, LucidPeer } from './types'

const invitation: LucidInvitation = {
  invitation: 'lucid://join/example',
  expires_at: '2026-12-04T12:15:00Z',
  grant_expires_at: '2026-12-11T12:00:00Z',
}

describe('the invite box shows one join code', () => {
  it('prefers the one copyable code', () => {
    expect(joinCodeFor({ ...invitation, join_code: 'tcjoin1.abc' })).toBe('tcjoin1.abc')
  })

  it('falls back to the raw invitation for an older hub', () => {
    expect(joinCodeFor(invitation)).toBe('lucid://join/example')
    expect(joinCodeFor({ ...invitation, join_code: '   ' })).toBe('lucid://join/example')
  })
})

describe('a helper row says what that computer offers', () => {
  const peer: LucidPeer = {
    peer_id: '12D3KooWHELPER',
    path: 'direct',
    authorized: true,
    nickname: 'Studio PC',
  }

  it('lists the offered models', () => {
    expect(offersText({ ...peer, offers: ['granite4.2-3b', 'gemma4-12b'] })).toBe(
      'Offers: granite4.2-3b, gemma4-12b',
    )
  })

  it('says plainly when nothing is offered yet', () => {
    expect(offersText(peer)).toBe('No models offered yet')
    expect(offersText({ ...peer, offers: [] })).toBe('No models offered yet')
  })

  it('shows the version a helper reported, or says it did not', () => {
    expect(versionText({ ...peer, version: '0.1.5' })).toBe('Version 0.1.5')
    expect(versionText({ ...peer, version: null })).toBe('Version not reported')
    expect(versionText(peer)).toBe('Version not reported')
  })
})
