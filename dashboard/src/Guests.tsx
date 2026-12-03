import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { useApiData } from './useApiData'
import type { CreatedGuest } from './types'

export function Guests() {
  const load = useCallback(() => api.guests(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [created, setCreated] = useState<CreatedGuest | null>(null)
  const [busy, setBusy] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)

  async function createInvite() {
    setBusy(true)
    setActionError(null)
    try {
      setCreated(await api.createGuest())
      reload()
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : 'Invite creation failed',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <section>
      <h1>Guest invites</h1>
      <p className="muted">
        Invite codes are stored as a hash; the full code is shown once, right
        after it is created.
      </p>
      {error ? <p className="error">{error}</p> : null}
      {actionError ? <p className="error">{actionError}</p> : null}
      <button type="button" onClick={() => void createInvite()} disabled={busy}>
        {busy ? 'Creating…' : 'Create invite'}
      </button>

      {created ? (
        <div className="invite-code" data-testid="new-invite-code">
          <p>New invite code (shown once):</p>
          <code>{created.code}</code>
          <p className="muted">Expires {when(created.expires_at)}</p>
        </div>
      ) : null}

      {loading && !data ? <p>Loading…</p> : null}
      {data && data.length === 0 ? (
        <p className="muted">No guest invites yet.</p>
      ) : null}
      {data && data.length > 0 ? (
        <table data-testid="guests-table">
          <thead>
            <tr>
              <th>Code prefix</th>
              <th>Invited by</th>
              <th>Expires</th>
              <th>Redeemed</th>
            </tr>
          </thead>
          <tbody>
            {data.map((guest) => (
              <tr key={guest.id}>
                <td className="mono">{guest.code_prefix}</td>
                <td>{guest.invited_by_name}</td>
                <td>{when(guest.expires_at)}</td>
                <td>{guest.redeemed_at ? when(guest.redeemed_at) : 'No'}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}
