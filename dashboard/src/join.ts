import type { LucidInvitation, LucidPeer } from './types'

/** The one string the person copies from "Invite a computer". */
export function joinCodeFor(invitation: LucidInvitation): string {
  const code = invitation.join_code?.trim()
  return code && code.length > 0 ? code : invitation.invitation
}

/** What an enrolled computer offers the group, in plain words. */
export function offersText(peer: LucidPeer): string {
  const offers = peer.offers ?? []
  return offers.length > 0 ? `Offers: ${offers.join(', ')}` : 'No models offered yet'
}

/** The software version a helper reported, in plain words. */
export function versionText(peer: LucidPeer): string {
  return peer.version ? `Version ${peer.version}` : 'Version not reported'
}
