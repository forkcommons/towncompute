import { useCallback, useState } from 'react'
import { api } from './api'
import { when } from './format'
import { Empty, LoadError, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { ProblemReport } from './types'

function who(report: ProblemReport): string {
  return report.display_name ?? 'Someone'
}

/**
 * Staff page listing every "Report a problem" message, newest first. Open
 * reports can be marked done.
 */
export function Reports() {
  const load = useCallback(() => api.problemReports(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  async function markDone(id: string) {
    setBusyId(id)
    setActionError(null)
    try {
      await api.markReportDone(id)
      reload()
      window.dispatchEvent(new Event('reports-changed'))
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : 'That report could not be closed.',
      )
    } finally {
      setBusyId(null)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="Problem reports"
        intro="Messages people sent from inside TownCompute. Newest first."
      />
      {error ? <LoadError message={error} onRetry={reload} /> : null}
      {actionError ? <p className="error-text" role="alert">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      {data && data.reports.length === 0 ? (
        <Empty title="No problem reports yet">
          When someone uses “Report a problem”, their message appears here.
        </Empty>
      ) : null}
      {data && data.reports.length > 0 ? (
        <div className="table-card">
          <div className="table-scroll">
            <table className="responsive-table">
              <caption className="sr-only">Problem reports, newest first</caption>
              <thead>
                <tr>
                  <th scope="col">When</th>
                  <th scope="col">Who</th>
                  <th scope="col">Problem</th>
                  <th scope="col">Contact</th>
                  <th scope="col">Status</th>
                  <th scope="col">
                    <span className="sr-only">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {data.reports.map((report) => (
                  <tr key={report.id}>
                    <td data-label="When">{when(report.created_at)}</td>
                    <td data-label="Who">
                      {who(report)}
                      <details className="report-details">
                        <summary className="small muted">Details</summary>
                        <span className="small block">
                          Role: {report.role}. Page: {report.page}.
                        </span>
                      </details>
                    </td>
                    <td className="report-message" data-label="Problem">
                      {report.message}
                    </td>
                    <td data-label="Contact">{report.contact_ok ? 'Yes' : 'No'}</td>
                    <td data-label="Status">
                      {report.status === 'open' ? (
                        <Pill tone="warn">Open</Pill>
                      ) : (
                        <Pill tone="off">Done</Pill>
                      )}
                    </td>
                    <td className="actions" data-label="Actions">
                      {report.status === 'open' ? (
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => void markDone(report.id)}
                          disabled={busyId === report.id}
                        >
                          {busyId === report.id ? 'Closing…' : 'Mark done'}
                        </button>
                      ) : null}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      ) : null}
    </section>
  )
}
