import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, ApiError } from './api'
import { useAuth } from './auth'

/** One sign-in form for everyone: staff land on the dashboard, members and
 * guests land on the chat page. */
export function SignIn() {
  const { signIn } = useAuth()
  const navigate = useNavigate()
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [guestOpen, setGuestOpen] = useState(false)
  const [code, setCode] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [forgotEmail, setForgotEmail] = useState('')
  const [forgotBusy, setForgotBusy] = useState(false)
  const [forgotNote, setForgotNote] = useState<string | null>(null)

  async function submit(event: FormEvent) {
    event.preventDefault()
    setBusy(true)
    setError(null)
    try {
      const user = await signIn(email, password)
      // An admin who has not finished the setup wizard carries on where they
      // stopped. Members and plain staff go straight to their pages.
      if (user.role === 'staff' && user.staff_role === 'admin') {
        const wizard = await api.setupWizard().catch(() => null)
        if (wizard && !wizard.completed) {
          navigate('/setup', { replace: true })
          return
        }
      }
      navigate(user.role === 'staff' ? '/activity' : '/chat', { replace: true })
    } catch (cause) {
      // A paused account gets the plain message the service sends.
      if (cause instanceof ApiError && cause.status === 403) {
        setError(cause.message)
      } else {
        setError('That email and password did not match.')
      }
    } finally {
      setBusy(false)
    }
  }

  async function requestReset(event: FormEvent) {
    event.preventDefault()
    if (forgotBusy) return
    setForgotBusy(true)
    setForgotNote(null)
    try {
      await api.forgotPassword(forgotEmail.trim())
      setForgotNote('If that email is on file, a reset link has been sent.')
      setForgotEmail('')
    } catch {
      setForgotNote('If that email is on file, a reset link has been sent.')
    } finally {
      setForgotBusy(false)
    }
  }

  function redeemCode(event: FormEvent) {
    event.preventDefault()
    const trimmed = code.trim()
    if (trimmed) navigate(`/guest/${encodeURIComponent(trimmed)}`)
  }

  return (
    <main className="auth-screen">
      <div className="auth-card">
        <form className="stack" onSubmit={(event) => void submit(event)}>
          <div>
            <h1>Sign in</h1>
            <p className="intro">
              Staff see the dashboard. Members and guests go straight to the
              chat.
            </p>
          </div>

          <div className="field">
            <label htmlFor="signin-email">Email</label>
            <input
              id="signin-email"
              name="email"
              type="email"
              autoComplete="username"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              required
            />
          </div>

          <div className="field">
            <label htmlFor="signin-password">Password</label>
            <input
              id="signin-password"
              name="password"
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              required
            />
          </div>

          {error ? (
            <p className="form-error" role="alert">
              {error}
            </p>
          ) : null}

          <button type="submit" className="btn btn-primary" disabled={busy}>
            {busy ? 'Signing in…' : 'Sign in'}
          </button>
        </form>

        <div className="signin-options">
          <details className="details">
            <summary>I have an invite link</summary>
            <p className="small muted">
              Open the link from the email or message you were sent. It takes
              you to a page where you choose your name and a password.
            </p>
          </details>

          <details
            className="details"
            open={guestOpen}
            onToggle={(event) => setGuestOpen(event.currentTarget.open)}
          >
            <summary>I have a guest code</summary>
            <form className="stack invite-code" onSubmit={redeemCode}>
              <div className="field">
                <label htmlFor="signin-guest-code">Guest code</label>
                <input
                  id="signin-guest-code"
                  type="text"
                  autoComplete="off"
                  value={code}
                  onChange={(event) => setCode(event.target.value)}
                />
              </div>
              <button
                type="submit"
                className="btn btn-secondary"
                disabled={!code.trim()}
              >
                Continue
              </button>
            </form>
          </details>
        </div>

        <details className="details">
          <summary>Forgot your password?</summary>
          <form className="stack invite-code" onSubmit={(event) => void requestReset(event)}>
            <p className="small muted">
              Enter your email and, if email is set up, we will send a reset
              link that works once for one hour.
            </p>
            <div className="field">
              <label htmlFor="signin-forgot-email">Email</label>
              <input
                id="signin-forgot-email"
                type="email"
                autoComplete="username"
                value={forgotEmail}
                onChange={(event) => setForgotEmail(event.target.value)}
              />
            </div>
            <button
              type="submit"
              className="btn btn-secondary"
              disabled={forgotBusy || !forgotEmail.trim()}
            >
              {forgotBusy ? 'Sending…' : 'Send a reset link'}
            </button>
            {forgotNote ? <p className="small muted">{forgotNote}</p> : null}
          </form>
        </details>

        <p className="auth-foot">
          No email set up? Ask a staff member of your organization to reset your
          password.
        </p>
      </div>
    </main>
  )
}
