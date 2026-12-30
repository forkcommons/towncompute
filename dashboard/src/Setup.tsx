import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { ApiError } from './api'
import { useAuth } from './auth'
import { PasswordStrength } from './ui'
import { HelperRole } from './HelperRole'

function emailLooksValid(email: string): boolean {
  return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
}

function RoleChoice({
  choice,
  onChange,
}: {
  choice: 'hub' | 'helper'
  onChange: (value: 'hub' | 'helper') => void
}) {
  return (
    <fieldset className="field">
      <legend>What should this computer do?</legend>
      <label className="choice choice-block">
        <span className="choice-line">
          <input
            type="radio"
            name="setup-role"
            value="hub"
            checked={choice === 'hub'}
            onChange={() => onChange('hub')}
          />
          Start a new hub here
        </span>
        <span className="choice-note">
          This computer keeps your organization&apos;s data and serves the dashboard.
        </span>
      </label>
      <label className="choice choice-block">
        <span className="choice-line">
          <input
            type="radio"
            name="setup-role"
            value="helper"
            checked={choice === 'helper'}
            onChange={() => onChange('helper')}
          />
          Make this computer a helper for an existing hub
        </span>
        <span className="choice-note">
          It adds its AI power to a hub that already exists. You need the join code
          from that hub.
        </span>
      </label>
    </fieldset>
  )
}

export function Setup() {
  const { completeSetup } = useAuth()
  const navigate = useNavigate()
  const [orgName, setOrgName] = useState('')
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [choice, setChoice] = useState<'hub' | 'helper'>('hub')

  const errors = {
    org: orgName.trim() ? '' : 'Enter your organization name.',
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
        org_name: orgName.trim(),
        name: name.trim(),
        email: email.trim(),
        password,
      })
      navigate('/setup', { replace: true })
    } catch (cause) {
      if (cause instanceof ApiError && cause.status === 403) {
        setError(
          'Do the first setup on the main computer itself or from a computer on the same local network.',
        )
      } else {
        setError(cause instanceof Error ? cause.message : 'Setup failed')
      }
    } finally {
      setBusy(false)
    }
  }

  if (choice === 'helper') {
    return (
      <main className="auth-screen">
        <div className="auth-card">
          <RoleChoice choice={choice} onChange={setChoice} />
          <HelperRole />
        </div>
      </main>
    )
  }

  return (
    <main className="auth-screen">
      <form className="auth-card" onSubmit={(event) => void submit(event)}>
        <RoleChoice choice={choice} onChange={setChoice} />
        <div>
          <h1>Set up TownCompute</h1>
          <p className="intro">
            Create the first staff account for your organization. You can invite
            the rest of the team afterwards.
          </p>
        </div>

        <div className="field">
          <label htmlFor="setup-org">
            Organization name<span className="required">*</span>
          </label>
          <input
            id="setup-org"
            type="text"
            autoComplete="organization"
            value={orgName}
            onChange={(event) => setOrgName(event.target.value)}
            aria-invalid={touched && errors.org ? 'true' : undefined}
            aria-describedby={
              touched && errors.org ? 'setup-org-error setup-org-help' : 'setup-org-help'
            }
          />
          {touched && errors.org ? (
            <span id="setup-org-error" className="field-error">
              {errors.org}
            </span>
          ) : null}
          <span id="setup-org-help" className="field-help">
            The name people will see, e.g. Riverton Public Library or Valley AI
            Co-op.
          </span>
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
            aria-describedby={touched && errors.name ? 'setup-name-error' : undefined}
          />
          {touched && errors.name ? (
            <span id="setup-name-error" className="field-error">
              {errors.name}
            </span>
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
            aria-describedby={
              touched && errors.email ? 'setup-email-error' : undefined
            }
          />
          {touched && errors.email ? (
            <span id="setup-email-error" className="field-error">
              {errors.email}
            </span>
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
            aria-describedby={
              touched && errors.password
                ? 'password-strength setup-password-error'
                : 'password-strength'
            }
          />
          <PasswordStrength password={password} />
          {touched && errors.password ? (
            <span id="setup-password-error" className="field-error">
              {errors.password}
            </span>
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
            aria-describedby={
              touched && errors.confirm ? 'setup-confirm-error' : undefined
            }
          />
          {touched && errors.confirm ? (
            <span id="setup-confirm-error" className="field-error">
              {errors.confirm}
            </span>
          ) : null}
        </div>

        {error ? <p className="form-error" role="alert">{error}</p> : null}

        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? 'Setting up…' : 'Create my account'}
        </button>
      </form>
    </main>
  )
}
