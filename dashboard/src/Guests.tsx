import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { Empty, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { CreatedGuest } from './types'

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

  async function copy() {
    if (!created) return
    try {
      await navigator.clipboard.writeText(created.code)
      setCopied(true)
    } catch {
      setCopied(false)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="Guest invites"
        intro="A guest invite is a one-time code you can hand to a visitor. The full code is shown once."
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
                    <th>Expires</th>
                    <th>Status</th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((guest) => (
                    <tr key={guest.id}>
                      <td className="mono">{guest.code_prefix}…</td>
                      <td>{guest.invited_by_name}</td>
                      <td>{when(guest.expires_at)}</td>
                      <td>
                        {guest.redeemed_at ? (
                          <Pill tone="off">Used</Pill>
                        ) : (
                          <Pill tone="ready">Ready to use</Pill>
                        )}
                      </td>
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
          title="Guest invite code"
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
            Shown once. Give it to your guest; it expires {when(created.expires_at)}.
          </p>
          <div className="invite-link" data-testid="new-invite-code">
            <input
              type="text"
              readOnly
              value={created.code}
              aria-label="Guest invite code"
              onFocus={(event) => event.target.select()}
            />
            <button type="button" className="btn btn-secondary" onClick={() => void copy()}>
              {copied ? 'Copied' : 'Copy'}
            </button>
          </div>
        </Modal>
      ) : null}
    </section>
  )
}
