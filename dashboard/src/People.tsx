import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { Empty, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { Person } from './types'

export function People() {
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
      setActionError(cause instanceof Error ? cause.message : 'Could not make a key')
    } finally {
      setBusyId(null)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="People & keys"
        intro="Everyone with a chat key. Keys are never shown after they are made."
      />
      {error ? <p className="error-text">{error}</p> : null}
      {actionError ? <p className="error-text">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No people yet.">
              People appear here once residents join.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="people-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Email</th>
                    <th>Role</th>
                    <th>Key</th>
                    <th>Key made</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {data.map((person) => (
                    <tr key={person.id}>
                      <td>{person.display_name}</td>
                      <td>{person.email ?? '—'}</td>
                      <td>{person.role === 'staff' ? 'Staff' : 'Resident'}</td>
                      <td>
                        {person.has_active_key ? (
                          <Pill tone="ready">Key ready</Pill>
                        ) : (
                          <Pill tone="off">No key</Pill>
                        )}
                      </td>
                      <td>{when(person.key_created_at)}</td>
                      <td className="actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busyId === person.id}
                          onClick={() => void issueKey(person)}
                        >
                          {busyId === person.id
                            ? 'Making…'
                            : person.has_active_key
                              ? 'Make a new key'
                              : 'Make key'}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}
    </section>
  )
}
