import { useEffect, useRef, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useT } from './i18n'
import { joinCodeProblem, roleView } from './roleChoice'
import { setupRefusal } from './setupRefusal'
import type { RoleProgress } from './roleChoice'

// Shown on the first-run page when "make this computer a helper" is chosen.
export function HelperRole() {
  const { t } = useT()
  const [code, setCode] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [started, setStarted] = useState(false)
  const [progress, setProgress] = useState<RoleProgress | null>(null)
  const [lost, setLost] = useState(0)
  const timer = useRef<number | undefined>(undefined)

  useEffect(() => {
    if (!started) return
    let stop = false
    async function poll() {
      try {
        const answer = await api.setupRoleStatus()
        if (stop) return
        setProgress(answer)
        setLost(0)
      } catch {
        if (stop) return
        setLost((count) => count + 1)
      }
      if (!stop) timer.current = window.setTimeout(() => void poll(), 3000)
    }
    timer.current = window.setTimeout(() => void poll(), 2000)
    return () => {
      stop = true
      window.clearTimeout(timer.current)
    }
  }, [started])

  async function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    setError(null)
    if (joinCodeProblem(code)) return
    setBusy(true)
    try {
      await api.setupBecomeHelper(code.trim())
      setStarted(true)
    } catch (cause) {
      setError(
        setupRefusal(cause, t) ??
          (cause instanceof Error ? cause.message : 'Could not start. Try again.'),
      )
    } finally {
      setBusy(false)
    }
  }

  if (started) {
    const view = roleView(progress, lost)
    return (
      <div aria-live="polite">
        <h1>{view.kind === 'done' ? 'Helper ready' : 'Setting up this helper'}</h1>
        <p className={view.kind === 'failed' ? 'form-error' : 'intro'} role={view.kind === 'failed' ? 'alert' : undefined}>
          {view.text}
        </p>
      </div>
    )
  }

  const problem = touched ? joinCodeProblem(code) : ''
  return (
    <form onSubmit={(event) => void submit(event)}>
      <h1>Make this computer a helper</h1>
      <p className="intro">
        On the hub computer, open &quot;Your computers&quot; and choose &quot;Invite a
        computer&quot;. Copy the code and paste it here.
      </p>
      <div className="field">
        <label htmlFor="helper-code">
          Join code<span className="required">*</span>
        </label>
        <input
          id="helper-code"
          type="text"
          autoComplete="off"
          spellCheck={false}
          value={code}
          onChange={(event) => setCode(event.target.value)}
          aria-invalid={problem ? 'true' : undefined}
          aria-describedby={problem ? 'helper-code-error' : undefined}
        />
        {problem ? (
          <span id="helper-code-error" className="field-error">
            {problem}
          </span>
        ) : null}
      </div>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <button type="submit" className="btn btn-primary" disabled={busy}>
        {busy ? 'Starting…' : 'Make this computer a helper'}
      </button>
    </form>
  )
}
