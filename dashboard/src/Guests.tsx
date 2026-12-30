import { useCallback, useState } from 'react'
import { api } from './api'
import { moneyWithCredits, when } from './format'
import { Empty, LoadError, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { CreatedGuest, GuestRow } from './types'
import { copyText } from './clipboard'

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
  return `${moneyWithCredits(guest.spend_cents)} of ${moneyWithCredits(
    guest.cap_cents,
  )}`
}

export function Guests() {
  const load = useCallback(() => api.guests(), [])
  const { data, error, loading, reload } = useApiData(load)
  const shareBase = useApiData(useCallback(() => api.shareBase(), []))
  const [created, setCreated] = useState<CreatedGuest | null>(null)
  const [copied, setCopied] = useState(false)
  const [copyFailed, setCopyFailed] = useState(false)
  const [busy, setBusy] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)

  // Links go to the saved address, not to this browser's local address.
  const base = shareBase.data?.base ?? window.location.origin
  const noAddress = shareBase.data ? !shareBase.data.has_address : false
  const guestLink = (code: string) => `${base}/guest/${code}`

  async function createInvite() {
    setBusy(true)
    setActionError(null)
    try {
      setCopied(false)
      setCopyFailed(false)
      setCreated(await api.createGuest())
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not make an invite')
    } finally {
      setBusy(false)
    }
  }

  async function copy(text: string) {
    const done = await copyText(text)
    setCopied(done)
    setCopyFailed(!done)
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
        One invite per person every 30 days. Each guest gets up to{' '}
        {moneyWithCredits(200)} of credit for 60 days.
      </p>
      {error ? <LoadError message={error} onRetry={reload} /> : null}
      {actionError ? <p className="error-text" role="alert">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      {noAddress ? (
        <p className="notice notice-warn" role="alert">
          Set the address first, or this link only works on this computer.
        </p>
      ) : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No guest invites yet.">
              Make one when a visitor needs to try the chat.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="guests-table" className="responsive-table">
                <thead>
                  <tr>
                    <th>Guest</th>
                    <th>Invited by</th>
                    <th>Ends</th>
                    <th>Used</th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((guest) => (
                    <tr key={guest.id}>
                      <td data-label="Guest">
                        {guest.guest_name ?? '—'}
                        <details className="guest-code-details">
                          <summary className="small muted">Invite details</summary>
                          <span className="mono small">
                            Code starts with {guest.code_prefix}…
                          </span>
                        </details>
                      </td>
                      <td data-label="Invited by">{guest.invited_by_name}</td>
                      <td data-label="Ends">
                        {guest.status === 'waiting'
                          ? when(guest.expires_at)
                          : statusPill(guest)}
                      </td>
                      <td data-label="Used">{used(guest)}</td>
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
          {noAddress ? (
            <p className="notice notice-warn" role="alert">
              Set the address first, or this link only works on this computer.
            </p>
          ) : null}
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
            <span className="sr-only" role="status" aria-live="polite">
              {copied ? 'Link copied' : ''}
            </span>
            {copyFailed ? (
              <p className="form-error" role="alert">Could not copy. Select the link and copy it yourself.</p>
            ) : null}
          </div>
        </Modal>
      ) : null}
    </section>
  )
}
