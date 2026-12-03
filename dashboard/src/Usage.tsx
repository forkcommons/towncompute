import { useCallback } from 'react'
import { api } from './api'
import { money, when } from './format'
import { useApiData } from './useApiData'
import type { UsageRow } from './types'

export function Usage() {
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
    <section>
      <h1>Usage</h1>
      <p className="muted">
        Recent requests with the LUCID receipt values and spend.
      </p>
      {error ? <p className="error">{error}</p> : null}
      {loading && !data ? <p>Loading…</p> : null}
      {data && data.length === 0 ? (
        <p className="muted">No usage recorded yet.</p>
      ) : null}
      {data && data.length > 0 ? (
        <table data-testid="usage-table">
          <thead>
            <tr>
              <th>When</th>
              <th>Model</th>
              <th>Served by</th>
              <th>Routed via</th>
              <th>Trust label</th>
              <th>Receipt verified</th>
              <th>Phase receipt</th>
              <th>Tokens in</th>
              <th>Tokens out</th>
              <th>Spend</th>
            </tr>
          </thead>
          <tbody>
            {data.map((row: UsageRow) => (
              <tr key={row.id}>
                <td>{when(row.created_at)}</td>
                <td>{row.model}</td>
                <td>{row.served_by ?? '—'}</td>
                <td>{row.x_lucid_routed_via ?? '—'}</td>
                <td>{row.x_lucid_trust_label ?? '—'}</td>
                <td>{row.x_lucid_receipt_verified ?? '—'}</td>
                <td className="mono">{row.x_phase_receipt ?? '—'}</td>
                <td>{row.tokens_in}</td>
                <td>{row.tokens_out}</td>
                <td>{money(row.spend_cents)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}
