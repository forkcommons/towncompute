import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { useApiData } from './useApiData'
import type { Person } from './types'

export function Keys() {
  const load = useCallback(() => api.people(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  async function issueKey(person: Person) {
    setBusyId(person.id)
    setActionError(null)
    try {
      await api.createKey(person.id)
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Key issue failed')
    } finally {
      setBusyId(null)
    }
  }

  return (
    <section>
      <h1>Keys</h1>
      <p className="muted">
        People and their personal LiteLLM key status. Keys are never shown.
      </p>
      {error ? <p className="error">{error}</p> : null}
      {actionError ? <p className="error">{actionError}</p> : null}
      {loading && !data ? <p>Loading…</p> : null}
      {data ? (
        <table data-testid="keys-table">
          <thead>
            <tr>
              <th>Name</th>
              <th>Email</th>
              <th>Role</th>
              <th>Key</th>
              <th>Key created</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {data.map((person) => (
              <tr key={person.id}>
                <td>{person.display_name}</td>
                <td>{person.email ?? '—'}</td>
                <td>{person.role}</td>
                <td>
                  <span
                    className={
                      person.has_active_key ? 'badge active' : 'badge none'
                    }
                  >
                    {person.has_active_key ? 'Active' : 'None'}
                  </span>
                </td>
                <td>{when(person.key_created_at)}</td>
                <td>
                  <button
                    type="button"
                    disabled={busyId === person.id}
                    onClick={() => void issueKey(person)}
                  >
                    {busyId === person.id
                      ? 'Issuing…'
                      : person.has_active_key
                        ? 'Re-issue key'
                        : 'Issue key'}
                  </button>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}
