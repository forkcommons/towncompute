import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { useAuth } from './auth'
import { PasswordStrength } from './ui'

function emailLooksValid(email: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
}

export function Setup() {
  const { completeSetup } = useAuth()
  const navigate = useNavigate()
  const [townName, setTownName] = useState('')
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const errors = {
    town: townName.trim() ? '' : 'Enter your town name.',
    name: name.trim() ? '' : 'Enter your name.',
    email: emailLooksValid(email) ? '' : 'Enter a valid email address.',
    password:
      password.length >= 8 ? '' : 'Use at least 8 characters.',
    confirm: confirm === password ? '' : 'The passwords do not match.',
  }
  const valid = Object.values(errors).every((value) => value === '')

  async function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    setError(null)
    if (!valid) return
    setBusy(true)
    try {
      await completeSetup({
        town_name: townName.trim(),
        name: name.trim(),
        email: email.trim(),
        password,
      })
      navigate('/activity', { replace: true })
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Setup failed')
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="auth-screen">
      <form className="auth-card" onSubmit={(event) => void submit(event)}>
        <div>
          <h1>Set up TownCompute</h1>
          <p className="intro">
            Create the first staff account for your town. You can invite the
            rest of the team afterwards.
          </p>
        </div>

        <div className="field">
          <label htmlFor="setup-town">
            Town name<span className="required">*</span>
          </label>
          <input
            id="setup-town"
            type="text"
            autoComplete="organization"
            value={townName}
            onChange={(event) => setTownName(event.target.value)}
            aria-invalid={touched && errors.town ? 'true' : undefined}
          />
          {touched && errors.town ? (
            <span className="field-error">{errors.town}</span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="setup-name">
            Your name<span className="required">*</span>
          </label>
          <input
            id="setup-name"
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
          <label htmlFor="setup-email">
            Email<span className="required">*</span>
          </label>
          <input
            id="setup-email"
            type="email"
            autoComplete="username"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            aria-invalid={touched && errors.email ? 'true' : undefined}
          />
          {touched && errors.email ? (
            <span className="field-error">{errors.email}</span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="setup-password">
            Password<span className="required">*</span>
          </label>
          <input
            id="setup-password"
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
          <label htmlFor="setup-confirm">
            Password again<span className="required">*</span>
          </label>
          <input
            id="setup-confirm"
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
          {busy ? 'Setting up…' : 'Create my account'}
        </button>
      </form>
    </main>
  )
}
