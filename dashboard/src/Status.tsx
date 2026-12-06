import { useCallback, useEffect } from 'react'
import { Link } from 'react-router-dom'
import { api } from './api'
import { overallHeadline, stateLabel, stateTone } from './health'
import { when } from './format'
import { useApiData } from './useApiData'
import { PageHead, Pill } from './ui'
import type { AlertEvent, HealthReport } from './types'

interface StatusData {
  health: HealthReport
  alerts: AlertEvent[]
}

function Detail({ text }: { text: string }) {
  return (
    <>
      {text
        .split('\n')
        .filter((line) => line.trim() !== '')
        .map((line) => (
          <p key={line} className="muted small">
            {line}
          </p>
        ))}
    </>
  )
}

export function Status() {
  const load = useCallback(async (): Promise<StatusData> => {
    const [health, alerts] = await Promise.all([api.health(), api.alerts()])
    return { health, alerts }
  }, [])

  const { data, error, loading, reload } = useApiData(load)

  // Refresh every 30 seconds while the page is open.
  useEffect(() => {
    const timer = setInterval(reload, 30_000)
    return () => clearInterval(timer)
  }, [reload])

  const health = data?.health
  const alerts = data?.alerts ?? []

  return (
    <section className="stack">
      <PageHead
        title="System status"
        intro="Whether every part of TownCompute is working, in plain words."
      />
      {error ? <p className="error-text" role="alert">{error}</p> : null}
      {loading && !data ? <p className="muted">Checking…</p> : null}

      {health ? (
        <>
          <div
            className={`status-headline status-${health.overall}`}
            role="status"
            data-testid="status-headline"
          >
            <strong>{overallHeadline(health.overall)}</strong>
            <span className="muted small">
              Checked {when(health.checked_at)} · refreshes every 30 seconds
            </span>
          </div>

          <ul className="status-list">
            {health.parts.map((part) => (
              <li
                className="card status-card"
                key={part.key}
                data-testid={`status-${part.key}`}
              >
                <div className="status-card-head">
                  <h2>{part.name}</h2>
                  <Pill tone={stateTone(part.state)}>
                    {stateLabel(part.state)}
                  </Pill>
                </div>
                <p>{part.message.replace(/:latest\b/g, '')}</p>
                {part.link ? <Link to={part.link.href}>{part.link.label}</Link> : null}
                {part.detail ? (
                  <details className="details">
                    <summary>Details</summary>
                    <Detail text={part.detail} />
                  </details>
                ) : null}
              </li>
            ))}
          </ul>

          <div className="card">
            <div className="settings-head">
              <h2>Recent alerts</h2>
              <p className="muted small">
                The last ten times a part changed state. Staff admins are emailed
                when something breaks and when it is fixed.
              </p>
            </div>
            {alerts.length === 0 ? (
              <p className="muted">There have been no alerts yet.</p>
            ) : (
              <ul className="alert-list" data-testid="alert-list">
                {alerts.map((event) => (
                  <li key={event.id}>
                    <Pill tone={stateTone(event.state)}>
                      {stateLabel(event.state)}
                    </Pill>
                    <span>
                      <strong>{event.part}</strong>: {event.message}
                    </span>
                    <span className="muted small">{when(event.created_at)}</span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      ) : null}
    </section>
  )
}
