import { useCallback } from 'react'
import { api } from './api'
import { money, when } from './format'
import { PageHead, Empty } from './ui'
import { useApiData } from './useApiData'
import type { UsageRow } from './types'

function answeredBy(row: UsageRow): string {
  if (!row.served_by) return 'LUCID'
  if (row.served_by === 'lucid') return 'LUCID'
  if (row.served_by === 'overflow') return 'Backup provider'
  return row.served_by
}

export function Activity() {
  const load = useCallback(async () => {
    const people = await api.people()
    const accounts = [
      ...new Set(
        people.flatMap((person) =>
          person.account_id ? [person.account_id] : [],
        ),
      ),
    ]
    const lists = await Promise.all(
      accounts.map((accountId) => api.usage(accountId, 50)),
    )
    return lists
      .flat()
      .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at))
      .slice(0, 50)
  }, [])

  const { data, error, loading } = useApiData(load)

  return (
    <section className="stack">
      <PageHead
        title="Activity"
        intro="Recent chats, who answered them, and what they cost."
      />
      {error ? <p className="error-text">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No chats yet.">
              Activity appears here after residents start using the chat page.
            </Empty>
          ) : (
            <>
              <div className="table-scroll">
                <table data-testid="activity-table">
                  <thead>
                    <tr>
                      <th>When</th>
                      <th>Answered by</th>
                      <th>Tokens in</th>
                      <th>Tokens out</th>
                      <th>Cost</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.map((row) => (
                      <tr key={row.id}>
                        <td>{when(row.created_at)}</td>
                        <td>{answeredBy(row)}</td>
                        <td>{row.tokens_in}</td>
                        <td>{row.tokens_out}</td>
                        <td>{money(row.spend_cents)}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
              <details className="details" style={{ padding: '0 1rem 1rem' }}>
                <summary>Show technical details</summary>
                <div className="table-scroll" style={{ marginTop: '0.75rem' }}>
                  <table>
                    <thead>
                      <tr>
                        <th>When</th>
                        <th>Model</th>
                        <th>Routed via</th>
                        <th>Trust label</th>
                        <th>Receipt verified</th>
                        <th>Phase receipt</th>
                        <th>Request</th>
                      </tr>
                    </thead>
                    <tbody>
                      {data.map((row) => (
                        <tr key={row.id}>
                          <td>{when(row.created_at)}</td>
                          <td className="mono">{row.model}</td>
                          <td>{row.x_lucid_routed_via ?? '—'}</td>
                          <td>{row.x_lucid_trust_label ?? '—'}</td>
                          <td>{row.x_lucid_receipt_verified ?? '—'}</td>
                          <td className="mono">{row.x_phase_receipt ?? '—'}</td>
                          <td className="mono">{row.litellm_request_id}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              </details>
            </>
          )}
        </div>
      ) : null}
    </section>
  )
}
