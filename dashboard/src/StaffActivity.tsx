import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { AUDIT_ACTIONS, auditActionLabel } from './securityHelpers'
import { Empty, PageHead } from './ui'
import { useApiData } from './useApiData'
import type { AuditRow } from './types'

/** Setting names as the Settings page says them. */
const SETTING_NAMES: Record<string, string> = {
  keep_chat_history: 'Keep chat history',
  chat_retention_days: 'Days chats are kept',
  tls_mode: 'HTTPS',
  monthly_allowance_cents: 'Monthly allowance (cents)',
  mode: 'Allowance mode',
  reminder_at_pct: 'Remind at (percent used)',
  grace_days: 'Grace period (days)',
  update_check_enabled: 'Check for updates',
  require_two_step: 'Staff must use two-step sign-in',
  local_only: 'Local-only mode',
  org_name: 'Organization name',
}

function settingName(key: string): string {
  const words = key.replace(/_/g, ' ')
  return SETTING_NAMES[key] ?? words.charAt(0).toUpperCase() + words.slice(1)
}

function plain(key: string, value: unknown): string {
  if (value === null || value === undefined || value === '') return 'not set'
  if (typeof value === 'boolean') return value ? 'Yes' : 'No'
  if (key === 'tls_mode' && value === 'none') return 'off'
  if (value === 'report_only') return 'Report only'
  if (value === 'enforce') return 'Stop at the limit'
  return typeof value === 'string' ? value : JSON.stringify(value)
}

function detailText(row: AuditRow): string {
  if (row.action === 'settings_changed') {
    const changes = (row.detail as { changes?: Record<string, { old: unknown; new: unknown }> })
      .changes
    if (changes) {
      return Object.entries(changes)
        .map(([key, value]) => `${settingName(key)}: ${plain(key, value.old)} → ${plain(key, value.new)}`)
        .join('; ')
    }
  }
  if (row.action === 'settings_changed' && typeof row.detail?.setting === 'string') {
    const { setting, old, new: next } = row.detail as { setting: string; old: unknown; new: unknown }
    return `${settingName(setting)}: ${plain(setting, old)} → ${plain(setting, next)}`
  }
  const entries = Object.entries(row.detail ?? {})
  if (entries.length === 0) return ''
  return entries
    .map(([key, value]) => `${settingName(key)}: ${plain(key, value)}`)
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
