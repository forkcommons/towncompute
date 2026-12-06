import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { AUDIT_ACTIONS, auditActionLabel } from './securityHelpers'
import { Empty, PageHead } from './ui'
import { useApiData } from './useApiData'
import type { AuditRow } from './types'

function detailText(row: AuditRow): string {
  if (row.action === 'settings_changed') {
    const changes = (row.detail as { changes?: Record<string, { old: unknown; new: unknown }> })
      .changes
    if (changes) {
      return Object.entries(changes)
        .map(([key, value]) => `${key}: ${String(value.old)} → ${String(value.new)}`)
        .join('; ')
    }
  }
  const entries = Object.entries(row.detail ?? {})
  if (entries.length === 0) return ''
  return entries
    .map(([key, value]) => `${key}: ${typeof value === 'string' ? value : JSON.stringify(value)}`)
    .join('; ')
}

/** Staff > Staff activity: a read-only list, newest first, 100 per page. */
export function StaffActivity() {
  const [staffId, setStaffId] = useState('')
  const [action, setAction] = useState('')
  const [page, setPage] = useState(1)

  const load = useCallback(
    () =>
      api.audit({
        staffId: staffId || undefined,
        action: action || undefined,
        page,
      }),
    [staffId, action, page],
  )
  const { data, error, loading } = useApiData(load)
  const staff = useApiData(useCallback(() => api.staff(), []))

  function chooseStaff(value: string) {
    setStaffId(value)
    setPage(1)
  }

  function chooseAction(value: string) {
    setAction(value)
    setPage(1)
  }

  return (
    <section className="stack">
      <PageHead
        title="Staff activity"
        intro="Who did what in this dashboard. Every staff action is recorded and kept for one year."
      />

      <section className="card stack">
        <div className="filter-row">
          <div className="field">
            <label htmlFor="audit-staff">Staff member</label>
            <select
              id="audit-staff"
              value={staffId}
              onChange={(event) => chooseStaff(event.target.value)}
            >
              <option value="">Everyone</option>
              {(staff.data ?? []).map((member) => (
                <option key={member.id} value={member.id}>
                  {member.display_name}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <label htmlFor="audit-action">Action</label>
            <select
              id="audit-action"
              value={action}
              onChange={(event) => chooseAction(event.target.value)}
            >
              <option value="">All actions</option>
              {AUDIT_ACTIONS.map((entry) => (
                <option key={entry.value} value={entry.value}>
                  {entry.label}
                </option>
              ))}
            </select>
          </div>
          <div className="field">
            <span className="field-help">&nbsp;</span>
            <a
              className="btn btn-secondary"
              href={api.auditCsvUrl({
                staffId: staffId || undefined,
                action: action || undefined,
              })}
              download="staff-activity.csv"
            >
              Download CSV
            </a>
          </div>
        </div>

        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading && !data ? <p className="muted">Loading…</p> : null}

        {data ? (
          <>
            {data.rows.length === 0 ? (
              <Empty title="Nothing here yet.">
                Staff actions will appear here as they happen.
              </Empty>
            ) : (
              <div className="table-scroll">
                <table data-testid="audit-table" className="responsive-table">
                  <thead>
                    <tr>
                      <th>When</th>
                      <th>Who</th>
                      <th>Action</th>
                      <th>About</th>
                      <th>Details</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.rows.map((row) => (
                      <tr key={row.id}>
                        <td data-label="When">{when(row.created_at)}</td>
                        <td data-label="Who">{row.actor_name}</td>
                        <td data-label="Action">{auditActionLabel(row.action)}</td>
                        <td data-label="About">{row.target_name ?? '—'}</td>
                        <td data-label="Details" className="small muted">
                          {detailText(row)}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}

            <div className="btn-row pager">
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={page <= 1}
                onClick={() => setPage((current) => Math.max(1, current - 1))}
              >
                Newer
              </button>
              <span className="muted small">
                Page {data.page} of {data.pages} ({data.total} rows)
              </span>
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={page >= data.pages}
                onClick={() => setPage((current) => current + 1)}
              >
                Older
              </button>
            </div>
          </>
        ) : null}
      </section>
    </section>
  )
}
