import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { useAuth } from './auth'
import { PasswordStrength } from './ui'

export function AcceptInvite() {
  const { token } = useParams<{ token: string }>()
  const { acceptInvite } = useAuth()
  const navigate = useNavigate()
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const errors = {
    name: name.trim() ? '' : 'Enter your name.',
    password: password.length >= 8 ? '' : 'Use at least 8 characters.',
    confirm: confirm === password ? '' : 'The passwords do not match.',
  }
  const valid = Object.values(errors).every((value) => value === '')

  async function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    setError(null)
    if (!valid || !token) return
    setBusy(true)
    try {
      await acceptInvite(token, name.trim(), password)
      navigate('/activity', { replace: true })
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'Could not accept this invite',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="auth-screen">
      <form className="auth-card" onSubmit={(event) => void submit(event)}>
        <div>
          <h1>Join your organization&apos;s staff</h1>
          <p className="intro">
            Choose your name and a password. This invite link works once.
          </p>
        </div>

        <div className="field">
          <label htmlFor="invite-name">
            Your name<span className="required">*</span>
          </label>
          <input
            id="invite-name"
            type="text"
            autoComplete="name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            aria-invalid={touched && errors.name ? 'true' : undefined}
          />
          {touched && errors.name ? (
            <span className="field-error">{errors.name}</span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="invite-password">
            Password<span className="required">*</span>
          </label>
          <input
            id="invite-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            aria-invalid={touched && errors.password ? 'true' : undefined}
          />
          <PasswordStrength password={password} />
          {touched && errors.password ? (
            <span className="field-error">{errors.password}</span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="invite-confirm">
            Password again<span className="required">*</span>
          </label>
          <input
            id="invite-confirm"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(event) => setConfirm(event.target.value)}
            aria-invalid={touched && errors.confirm ? 'true' : undefined}
          />
          {touched && errors.confirm ? (
            <span className="field-error">{errors.confirm}</span>
          ) : null}
        </div>

        {error ? <p className="form-error">{error}</p> : null}

        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? 'Joining…' : 'Create my account'}
        </button>
      </form>
    </main>
  )
}
