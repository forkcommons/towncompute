import { useCallback } from 'react'
import { answerShares, ANSWER_LABELS } from './answeredShares'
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
    const route = row.x_lucid_routed_via
    if (route === 'trusted-circle-sharded') return 'several computers together'
    return route === 'peer' || route === 'coop' ? 'another computer here' : 'this computer'
  }
  return row.served_by === 'overflow'
    ? 'backup service'
    : `backup service (${row.served_by})`
}

const SENT_THROUGH: Record<string, string> = {
  local: 'this computer',
  peer: 'another computer here',
  coop: 'another computer here',
  'trusted-circle-sharded': 'several computers together',
}

function yesNo(value: string | null): string {
  if (value === 'true') return 'Yes'
  if (value === 'false') return 'No'
  return value ?? '—'
}

const SHARE_COLUMNS = ['here', 'peer', 'group', 'backup'] as const

function heading(key: (typeof SHARE_COLUMNS)[number]): string {
  return ANSWER_LABELS[key].replace(/^./, (first) => first.toUpperCase())
}

/** Split a day's counts into a plain "answered by" sentence. */
function answeredByDay(metric: DailyMetric): string {
  const shares = answerShares(metric)
  if (!shares) return '—'
  return SHARE_COLUMNS.filter((key) => shares[key] !== null)
    .map((key) => `${shares[key]} ${ANSWER_LABELS[key]}`)
    .join(', ')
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
  const shares = metrics.map(answerShares)
  // Only the columns that hold something.
  const columns = SHARE_COLUMNS.filter((key) =>
    shares.some((share) => share !== null && share[key] !== null),
  )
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
                    {columns.map((key) => (
                      <th key={key}>{heading(key)}</th>
                    ))}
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
                      {columns.map((key) => (
                        <td key={key} data-label={heading(key)}>
                          {shares[index] ? (shares[index][key] ?? '0%') : '—'}
                        </td>
                      ))}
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
                              {row.x_lucid_routed_via
                                ? (SENT_THROUGH[row.x_lucid_routed_via] ?? row.x_lucid_routed_via)
                                : '—'}
                            </td>
                            <td data-label="Trust check">
                              {row.x_lucid_trust_label ?? '—'}
                            </td>
                            <td data-label="Receipt checked">
                              {yesNo(row.x_lucid_receipt_verified)}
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
