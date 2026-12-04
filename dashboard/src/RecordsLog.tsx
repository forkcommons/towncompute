import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { actionLabel } from './records'
import { Empty, PageHead } from './ui'
import { useApiData } from './useApiData'
import type { RecordsAction } from './types'

const ACTIONS: RecordsAction[] = [
  'retention_delete',
  'export',
  'delete_on_request',
]

/** Settings > Records > Records log. Read-only: there is no delete route. */
export function RecordsLog() {
  const [filter, setFilter] = useState<RecordsAction | ''>('')
  const load = useCallback(
    () => api.recordsLog(filter === '' ? undefined : filter),
    [filter],
  )
  const { data, error, loading } = useApiData(load)

  return (
    <section className="stack">
      <PageHead
        title="Records log"
        intro="Every export and deletion of chat records, newest first. Staff cannot change or delete this log."
      />

      <div className="field" style={{ maxWidth: '24rem' }}>
        <label htmlFor="records-log-filter">Show</label>
        <select
          id="records-log-filter"
          value={filter}
          onChange={(event) =>
            setFilter(event.target.value as RecordsAction | '')
          }
        >
          <option value="">Everything</option>
          {ACTIONS.map((action) => (
            <option key={action} value={action}>
              {actionLabel(action)}
            </option>
          ))}
        </select>
      </div>

      {error ? <p className="error-text">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        data.length === 0 ? (
          <Empty title="No records activity yet.">
            Exports, deletions on request and automatic retention deletions
            appear here.
          </Empty>
        ) : (
          <div
            className="table-scroll"
            tabIndex={0}
            role="region"
            aria-label="Records log"
          >
            <table data-testid="records-log-table">
              <thead>
                <tr>
                  <th>When</th>
                  <th>What</th>
                  <th>Whose records</th>
                  <th>By</th>
                  <th>Reason</th>
                  <th>Chats</th>
                </tr>
              </thead>
              <tbody>
                {data.map((row) => (
                  <tr key={row.id}>
                    <td>{when(row.created_at)}</td>
                    <td>{actionLabel(row.action)}</td>
                    <td>{row.person_name ?? '—'}</td>
                    <td>{row.staff_name ?? 'Automatic'}</td>
                    <td>{row.reason ?? '—'}</td>
                    <td>{row.chat_count}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )
      ) : null}
    </section>
  )
}
