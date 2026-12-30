import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import { groupSecret } from './securityHelpers'
import { PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { TwoStepStart } from './types'
import { copyText } from './clipboard'

/** The staff member's own "Sign-in security" page: turn two-step sign-in on
 * with an authenticator app, or off again. */
export function Security() {
  const { refresh, me } = useAuth()
  const navigate = useNavigate()
  const load = useCallback(() => api.twoStepStatus(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [setup, setSetup] = useState<TwoStepStart | null>(null)
  const [code, setCode] = useState('')
  const [recoveryCodes, setRecoveryCodes] = useState<string[] | null>(null)
  const [busy, setBusy] = useState(false)
  const [formError, setFormError] = useState<string | null>(null)
  const [password, setPassword] = useState('')
  const [copyNote, setCopyNote] = useState<string | null>(null)

  async function begin() {
    setBusy(true)
    setFormError(null)
    try {
      const started = await api.startTwoStep()
      setSetup(started)
      setCode('')
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'Could not start setup')
    } finally {
      setBusy(false)
    }
  }

  async function confirm(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setFormError(null)
    try {
      const result = await api.confirmTwoStep(code.trim())
      setRecoveryCodes(result.recovery_codes)
      setSetup(null)
      reload()
      await refresh()
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'That code did not match')
    } finally {
      setBusy(false)
    }
  }

  async function turnOff(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setFormError(null)
    try {
      await api.disableTwoStep(password)
      setPassword('')
      reload()
      await refresh()
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'Could not turn it off')
    } finally {
      setBusy(false)
    }
  }

  async function copyCodes() {
    if (!recoveryCodes) return
    const done = await copyText(recoveryCodes.join('\n'))
    setCopyNote(done ? 'Copied' : 'Could not copy. Select the codes and copy them yourself.')
  }

  function finish() {
    setRecoveryCodes(null)
    navigate('/activity', { replace: true })
  }

  if (!data) {
    return (
      <section className="stack">
        <PageHead title="Sign-in security" intro="Two-step sign-in for your account." />
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }

  if (recoveryCodes) {
    return (
      <section className="stack">
        <PageHead
          title="Save your recovery codes"
          intro="These codes let you sign in if you lose your phone. Each one works once."
        />
        <section className="card stack">
          <p className="notice notice-warning" role="alert">
            This is the only time these codes are shown. Print them or save them
            somewhere safe.
          </p>
          <ul className="recovery-codes" data-testid="recovery-codes">
            {recoveryCodes.map((item) => (
              <li key={item} className="mono">
                {item}
              </li>
            ))}
          </ul>
          <div className="btn-row">
            <button type="button" className="btn btn-secondary" onClick={() => void copyCodes()}>
              Copy all
            </button>
            <button type="button" className="btn btn-primary" onClick={finish}>
              I saved my codes
            </button>
          </div>
          {copyNote ? (
            <p className="small muted" role="status">
              {copyNote}
            </p>
          ) : null}
        </section>
      </section>
    )
  }

  return (
    <section className="stack">
      <PageHead
        title="Sign-in security"
        intro="Two-step sign-in asks for a code from your phone as well as your password."
      />

      {data.required || me?.two_step_required_setup ? (
        <p className="notice notice-warn" role="alert" data-testid="must-enrol">
          Your organization requires two-step sign-in for everyone. You must set
          it up before you can use the dashboard.
        </p>
      ) : null}

      <section className="card stack">
        <h2>Two-step sign-in</h2>
        <p>
          {data.enabled ? (
            <Pill tone="ready">On</Pill>
          ) : (
            <Pill tone="off">Off</Pill>
          )}
        </p>
        {data.enabled ? (
          <p className="muted small">
            {data.recovery_codes_left} recovery{' '}
            {data.recovery_codes_left === 1 ? 'code is' : 'codes are'} left.
          </p>
        ) : null}

        {!data.enabled && !setup ? (
          <div className="btn-row">
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy}
              onClick={() => void begin()}
            >
              {busy ? 'Starting…' : 'Turn on two-step sign-in'}
            </button>
          </div>
        ) : null}

        {setup ? (
          <form className="stack" onSubmit={(event) => void confirm(event)}>
            <h3>1. Add this key to your authenticator app</h3>
            <p className="muted small">
              In your app choose &quot;Add account&quot; and then &quot;Enter a setup
              key&quot;. Type the key exactly.
            </p>
            <p className="secret-key mono" data-testid="two-step-secret">
              {groupSecret(setup.secret)}
            </p>
            <p className="small">
              <a href={setup.otpauth_uri}>Open in an authenticator app</a>
            </p>
            <h3>2. Type the 6-digit code the app shows</h3>
            <div className="field">
              <label htmlFor="two-step-confirm">Code</label>
              <input
                id="two-step-confirm"
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                value={code}
                onChange={(event) => setCode(event.target.value)}
              />
            </div>
            <div className="btn-row">
              <button type="submit" className="btn btn-primary" disabled={busy || code.trim().length < 6}>
                {busy ? 'Checking…' : 'Turn on two-step sign-in'}
              </button>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setSetup(null)}
              >
                Cancel
              </button>
            </div>
          </form>
        ) : null}

        {data.enabled && !data.required ? (
          <form className="stack" onSubmit={(event) => void turnOff(event)}>
            <h3>Turn two-step sign-in off</h3>
            <div className="field">
              <label htmlFor="two-step-password">Your password</label>
              <input
                id="two-step-password"
                type="password"
                autoComplete="current-password"
                value={password}
                onChange={(event) => setPassword(event.target.value)}
              />
            </div>
            <div className="btn-row">
              <button
                type="submit"
                className="btn btn-danger"
                disabled={busy || !password}
              >
                {busy ? 'Turning off…' : 'Turn off two-step sign-in'}
              </button>
            </div>
          </form>
        ) : null}

        {formError ? <p className="form-error" role="alert">{formError}</p> : null}
      </section>

      <p className="muted small">
        Signed in as {me?.display_name ?? 'staff'}. If you lose your phone, use a
        recovery code or ask an admin to reset two-step sign-in for you.
      </p>
    </section>
  )
}
