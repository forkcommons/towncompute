import { useState } from 'react'
import { api } from './api'
import { saveBundle, SUPPORT_INCLUDES, SUPPORT_REMOVED } from './supportHelpers'

/** Settings > Support. Admin-only screen (Settings is admin-only). */
export function SupportSection() {
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  async function download() {
    if (busy) return
    setBusy(true)
    setError(null)
    setNote(null)
    try {
      const { blob, filename } = await api.supportBundle()
      saveBundle(blob, filename)
      setNote('The support bundle is downloaded.')
    } catch (cause) {
      setError(
        cause instanceof Error
          ? cause.message
          : 'The support bundle could not be made',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="support-heading" data-testid="support-settings">
      <div>
        <h2 id="support-heading">Support</h2>
        <p className="muted small">
          Send this file to whoever helps you run TownCompute. It has the facts
          a helper needs and nothing about what members wrote.
        </p>
      </div>
      <div className="support-lists">
        <div>
          <h3>What is inside</h3>
          <ul className="small">
            {SUPPORT_INCLUDES.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
        </div>
        <div>
          <h3>What is removed</h3>
          <ul className="small">
            {SUPPORT_REMOVED.map((item) => (
              <li key={item}>{item}</li>
            ))}
          </ul>
        </div>
      </div>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      {note ? (
        <p className="small" role="status" data-testid="support-note">
          {note}
        </p>
      ) : null}
      <div className="btn-row">
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy}
          onClick={() => void download()}
          data-testid="support-download"
        >
          {busy ? 'Making the bundle…' : 'Download support bundle'}
        </button>
      </div>
    </section>
  )
}
