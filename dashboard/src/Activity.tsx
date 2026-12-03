import { useCallback } from 'react'
import { api } from './api'
import { money, when } from './format'
import { PageHead, Empty } from './ui'
import { useApiData } from './useApiData'
import type { DailyMetric, UsageRow } from './types'

function answeredBy(row: UsageRow): string {
  if (!row.served_by) return 'LUCID'
  if (row.served_by === 'lucid') return 'LUCID'
  if (row.served_by === 'overflow') return 'Backup provider'
  return row.served_by
}

/** Split a day's served_by counts into LUCID, peers and named backups. */
function shares(metric: DailyMetric): { lucid: string; peer: string; backup: string } {
  const total = Object.values(metric.served_by).reduce((sum, n) => sum + n, 0)
  if (total === 0) return { lucid: '—', peer: '—', backup: '—' }
  const lucid = metric.served_by['lucid'] ?? 0
  const peer = metric.served_by['overflow'] ?? 0
  const backup = total - lucid - peer
  const pct = (n: number) => `${Math.round((n / total) * 100)}%`
  return { lucid: pct(lucid), peer: pct(peer), backup: pct(backup) }
}

function dayLabel(day: string): string {
  const parsed = new Date(`${day}T00:00:00`)
  return Number.isNaN(parsed.getTime()) ? day : parsed.toLocaleDateString()
}

function DailyTotals({ metrics }: { metrics: DailyMetric[] }) {
  return (
    <div className="table-card">
      <div className="table-title">
        <h2>Daily totals</h2>
        <span className="muted small">Last 14 days · energy is estimated</span>
      </div>
      {metrics.length === 0 ? (
        <Empty title="No daily totals yet.">
          A row is written each day after midnight.
        </Empty>
      ) : (
        <div className="table-scroll">
          <table data-testid="daily-totals">
            <thead>
              <tr>
                <th>Day</th>
                <th>Requests</th>
                <th>Tokens</th>
                <th>Spend</th>
                <th>Energy (est.)</th>
                <th>LUCID</th>
                <th>Peers</th>
                <th>Backup</th>
              </tr>
            </thead>
            <tbody>
              {metrics.map((metric) => {
                const share = shares(metric)
                return (
                  <tr key={metric.day}>
                    <td>{dayLabel(metric.day)}</td>
                    <td>{metric.requests}</td>
                    <td>{metric.tokens}</td>
                    <td>{money(metric.spend_cents)}</td>
                    <td>{metric.energy_wh_est.toFixed(2)} Wh</td>
                    <td>{share.lucid}</td>
                    <td>{share.peer}</td>
                    <td>{share.backup}</td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      )}
    </div>
  )
}

export function Activity() {
  const load = useCallback(async () => {
    const [people, metrics] = await Promise.all([api.people(), api.metrics(14)])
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
    const rows = lists
      .flat()
      .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at))
      .slice(0, 50)
    return { rows, metrics }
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
        <div className="stack">
          <DailyTotals metrics={data.metrics} />
          <div className="table-card">
            {data.rows.length === 0 ? (
              <Empty title="No chats yet.">
                Activity appears here after people start using the chat page.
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
                      {data.rows.map((row) => (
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
                        {data.rows.map((row) => (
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
        </div>
      ) : null}
    </section>
  )
}
