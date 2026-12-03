import { useCallback, useState } from 'react'
import { api } from './api'
import { money, when } from './format'
import { Empty, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { CreatedGuest, GuestRow } from './types'

function guestLink(code: string): string {
  return `${window.location.origin}/guest/${code}`
}

function statusPill(guest: GuestRow) {
  if (guest.status === 'expired') {
    return <Pill tone="off">Expired</Pill>
  }
  if (guest.status === 'active') {
    return <Pill tone="ready">Active until {when(guest.expires_at)}</Pill>
  }
  return <Pill tone="warn">Waiting</Pill>
}

function used(guest: GuestRow): string {
  if (guest.status !== 'active' && guest.spend_cents === 0) return '—'
  return `${money(guest.spend_cents)} of ${money(guest.cap_cents)}`
}

export function Guests() {
  const load = useCallback(() => api.guests(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [created, setCreated] = useState<CreatedGuest | null>(null)
  const [copied, setCopied] = useState(false)
  const [busy, setBusy] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)

  async function createInvite() {
    setBusy(true)
    setActionError(null)
    try {
      setCopied(false)
      setCreated(await api.createGuest())
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not make an invite')
    } finally {
      setBusy(false)
    }
  }

  async function copy(text: string) {
    try {
      await navigator.clipboard.writeText(text)
      setCopied(true)
    } catch {
      setCopied(false)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="Guest invites"
        intro="Hand a visitor one invite. They set their name and email, then use the chat page."
        actions={
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void createInvite()}
            disabled={busy}
          >
            {busy ? 'Making…' : 'Make a guest invite'}
          </button>
        }
      />
      <p className="muted small" data-testid="guest-rule">
        One invite per person every 30 days. Each guest gets up to $2.00 of
        credit for 60 days.
      </p>
      {error ? <p className="error-text">{error}</p> : null}
      {actionError ? <p className="error-text">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No guest invites yet.">
              Make one when a visitor needs to try the chat.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="guests-table">
                <thead>
                  <tr>
                    <th>Code starts with</th>
                    <th>Invited by</th>
                    <th>Guest</th>
                    <th>Status</th>
                    <th>Used</th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((guest) => (
                    <tr key={guest.id}>
                      <td className="mono">{guest.code_prefix}…</td>
                      <td>{guest.invited_by_name}</td>
                      <td>{guest.guest_name ?? '—'}</td>
                      <td>{statusPill(guest)}</td>
                      <td>{used(guest)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}

      {created ? (
        <Modal
          title="Guest invite"
          onClose={() => setCreated(null)}
          footer={
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setCreated(null)}
            >
              Done
            </button>
          }
        >
          <p className="muted small">
            Share this link with your guest. It works once and is not shown
            again.
          </p>
          <div className="invite-link" data-testid="new-invite-code">
            <input
              type="text"
              readOnly
              value={guestLink(created.code)}
              aria-label="Guest invite link"
              onFocus={(event) => event.target.select()}
            />
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void copy(guestLink(created.code))}
            >
              {copied ? 'Copied' : 'Copy'}
            </button>
          </div>
        </Modal>
      ) : null}
    </section>
  )
}
