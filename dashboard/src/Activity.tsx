import { useCallback } from 'react'
import { api } from './api'
import { moneyWithCredits, when } from './format'
import { PageHead, Empty } from './ui'
import { useT } from './i18n'
import { useApiData } from './useApiData'
import type { DailyMetric, UsageRow } from './types'

/** Who answered, in words a clerk understands. */
function answeredBy(row: UsageRow): string {
  if (
    !row.served_by ||
    row.served_by === 'lucid' ||
    row.served_by === 'strata'
  ) {
    return row.x_lucid_routed_via === 'peer' || row.x_lucid_routed_via === 'coop'
      ? 'another computer here'
      : 'this computer'
  }
  return row.served_by === 'overflow'
    ? 'backup service'
    : `backup service (${row.served_by})`
}

/** Split a day's served_by counts into a plain "answered by" sentence. */
function answeredByDay(metric: DailyMetric): string {
  const total = Object.values(metric.served_by).reduce((sum, n) => sum + n, 0)
  if (total === 0) return '—'
  const lucid = (metric.served_by['lucid'] ?? 0) + (metric.served_by['strata'] ?? 0)
  const peer = metric.served_by['overflow'] ?? 0
  const backup = total - lucid - peer
  const pct = (n: number) => Math.round((n / total) * 100)
  const parts: string[] = []
  if (lucid > 0) parts.push(`${pct(lucid)}% this computer`)
  if (peer > 0) parts.push(`${pct(peer)}% another computer here`)
  if (backup > 0) parts.push(`${pct(backup)}% backup service`)
  return parts.join(', ')
}

function dayLabel(day: string): string {
  const parsed = new Date(`${day}T00:00:00`)
  return Number.isNaN(parsed.getTime())
    ? day
    : parsed.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
}

/** True when every value in a column is the em dash. */
function allDash(values: string[]): boolean {
  return values.length > 0 && values.every((value) => value === '—')
}

function DailyTotals({ metrics }: { metrics: DailyMetric[] }) {
  const { t } = useT()
  const factor = metrics[0]?.energy_factor_wh_per_1k ?? 0.525
  const source = metrics[0]?.energy_source_url
  const shares = metrics.map((metric) => {
    const total = Object.values(metric.served_by).reduce((sum, n) => sum + n, 0)
    if (total === 0) return { lucid: '—', peer: '—', backup: '—' }
    const lucid =
      (metric.served_by['lucid'] ?? 0) + (metric.served_by['strata'] ?? 0)
    const peer = metric.served_by['overflow'] ?? 0
    const backup = total - lucid - peer
    const pct = (n: number) => `${Math.round((n / total) * 100)}%`
    return { lucid: pct(lucid), peer: pct(peer), backup: pct(backup) }
  })
  const lucidDash = allDash(shares.map((share) => share.lucid))
  const peerDash = allDash(shares.map((share) => share.peer))
  const backupDash = allDash(shares.map((share) => share.backup))
  const answeredValues = metrics.map(answeredByDay)
  const answeredDash = allDash(answeredValues)

  return (
    <div className="table-card">
      <div className="table-title">
        <h2>Daily totals</h2>
        <span className="muted small">Last 14 days</span>
      </div>
      {metrics.length === 0 ? (
        <Empty title="No daily totals yet.">
          A row is written each day after midnight.
        </Empty>
      ) : (
        <>
          <div className="table-scroll">
            <table data-testid="daily-totals" className="responsive-table">
              <thead>
                <tr>
                  <th>Day</th>
                  <th>Requests</th>
                  <th>Spend</th>
                  {answeredDash ? null : <th>Answered by</th>}
                </tr>
              </thead>
              <tbody>
                {metrics.map((metric, index) => (
                  <tr key={metric.day}>
                    <td data-label="Day">{dayLabel(metric.day)}</td>
                    <td data-label="Requests">{metric.requests}</td>
                    <td data-label="Spend">{moneyWithCredits(metric.spend_cents)}</td>
                    {answeredDash ? null : (
                      <td data-label="Answered by">{answeredValues[index]}</td>
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          <details className="details activity-details">
            <summary>Details: tokens and energy</summary>
            <p className="muted small">
              {t('activity.energyEstimate', { factor })}{' '}
              {source ? (
                <a href={source} target="_blank" rel="noreferrer">
                  {t('activity.energySource')}
                </a>
              ) : null}
            </p>
            <div className="table-scroll">
              <table className="responsive-table">
                <thead>
                  <tr>
                    <th>Day</th>
                    <th>Tokens</th>
                    <th>Energy (est.)</th>
                    {lucidDash ? null : <th>This computer</th>}
                    {peerDash ? null : <th>Another computer here</th>}
                    {backupDash ? null : <th>Backup service</th>}
                  </tr>
                </thead>
                <tbody>
                  {metrics.map((metric, index) => (
                    <tr key={metric.day}>
                      <td data-label="Day">{dayLabel(metric.day)}</td>
                      <td data-label="Tokens">{metric.tokens}</td>
                      <td data-label="Energy (est.)">
                        {metric.energy_wh_est.toFixed(2)} Wh
                      </td>
                      {lucidDash ? null : (
                        <td data-label="This computer">{shares[index].lucid}</td>
                      )}
                      {peerDash ? null : (
                        <td data-label="Another computer here">
                          {shares[index].peer}
                        </td>
                      )}
                      {backupDash ? null : (
                        <td data-label="Backup service">
                          {shares[index].backup}
                        </td>
                      )}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </details>
        </>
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
    const names = new Map(
      people.flatMap((person) =>
        person.account_id
          ? [[person.account_id, person.display_name] as const]
          : [],
      ),
    )
    const lists = await Promise.all(
      accounts.map((accountId) => api.usage(accountId, 50)),
    )
    const rows = lists
      .flat()
      .sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at))
      .slice(0, 50)
    return { rows, metrics, names }
  }, [])

  const { data, error, loading } = useApiData(load)

  return (
    <section className="stack">
      <PageHead
        title="Activity"
        intro="Recent chats, who answered them, and what they cost."
      />
      {error ? <p className="error-text" role="alert">{error}</p> : null}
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
                  <table data-testid="activity-table" className="responsive-table">
                    <thead>
                      <tr>
                        <th>Who</th>
                        <th>When</th>
                        <th>Cost</th>
                        <th>Answered by</th>
                      </tr>
                    </thead>
                    <tbody>
                      {data.rows.map((row) => (
                        <tr key={row.id}>
                          <td data-label="Who">
                            {data.names.get(row.account_id) ?? '—'}
                          </td>
                          <td data-label="When">{when(row.created_at)}</td>
                          <td data-label="Cost">
                            {moneyWithCredits(row.spend_cents)}
                          </td>
                          <td data-label="Answered by">{answeredBy(row)}</td>
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
                <details className="details activity-details">
                  <summary>Details: tokens and technical</summary>
                  {data.rows.some((row) =>
                    row.x_lucid_trust_label?.startsWith('helper '),
                  ) ? (
                    <p className="muted small">
                      “helper” and a number under “Trust check” is the computer
                      that answered. “Your computers” shows the same number.
                    </p>
                  ) : null}
                  <div className="table-scroll">
                    <table className="responsive-table">
                      <thead>
                        <tr>
                          <th>When</th>
                          <th>Model</th>
                          <th>Tokens</th>
                          <th>Sent through</th>
                          <th>Trust check</th>
                          <th>Receipt checked</th>
                          <th>Record</th>
                          <th>Request number</th>
                        </tr>
                      </thead>
                      <tbody>
                        {data.rows.map((row) => (
                          <tr key={row.id}>
                            <td data-label="When">{when(row.created_at)}</td>
                            <td className="mono" data-label="Model">
                              {row.model}
                            </td>
                            <td data-label="Tokens">
                              {row.tokens_in} in / {row.tokens_out} out
                            </td>
                            <td data-label="Sent through">
                              {row.x_lucid_routed_via ?? '—'}
                            </td>
                            <td data-label="Trust check">
                              {row.x_lucid_trust_label ?? '—'}
                            </td>
                            <td data-label="Receipt checked">
                              {row.x_lucid_receipt_verified ?? '—'}
                            </td>
                            <td className="mono" data-label="Record">
                              {row.x_phase_receipt ?? '—'}
                            </td>
                            <td className="mono" data-label="Request number">
                              {row.request_id}
                            </td>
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
