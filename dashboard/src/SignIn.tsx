import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, ApiError } from './api'
import { useAuth } from './auth'
import { LanguageSwitch, serviceError, useT } from './i18n'

/** One sign-in form for everyone: staff land on the dashboard, members and
 * guests land on the chat page (or the welcome page until they accept the
 * notice). */
export function SignIn() {
  const { signIn, setup } = useAuth()
  const { t } = useT()
  const orgTitle = setup?.org_name?.trim() || t('signin.title')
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
      // A paused account carries a stable code; the page shows its own words.
      if (cause instanceof ApiError && cause.status === 403) {
        setError(serviceError(t, cause.code, cause.message))
      } else {
        setError(t('signin.badCredentials'))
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
      setForgotNote(t('signin.forgotNote'))
      setForgotEmail('')
    } catch {
      setForgotNote(t('signin.forgotNote'))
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
        <div className="auth-lang">
          <LanguageSwitch />
        </div>
        <form className="stack" onSubmit={(event) => void submit(event)}>
          <div>
            <h1>{orgTitle}</h1>
            <p className="intro">{t('signin.intro')}</p>
          </div>

          <div className="field">
            <label htmlFor="signin-email">{t('signin.email')}</label>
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
            <label htmlFor="signin-password">{t('signin.password')}</label>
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
            {busy ? t('signin.signingIn') : t('signin.submit')}
          </button>
        </form>

        <div className="signin-options">
          <details className="details">
            <summary>{t('signin.inviteSummary')}</summary>
            <p className="small muted">{t('signin.inviteBody')}</p>
          </details>

          <details
            className="details"
            open={guestOpen}
            onToggle={(event) => setGuestOpen(event.currentTarget.open)}
          >
            <summary>{t('signin.guestSummary')}</summary>
            <form className="stack invite-code" onSubmit={redeemCode}>
              <div className="field">
                <label htmlFor="signin-guest-code">{t('signin.guestCode')}</label>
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
                {t('signin.continue')}
              </button>
            </form>
          </details>
        </div>

        <details className="details">
          <summary>{t('signin.forgotSummary')}</summary>
          <form
            className="stack invite-code"
            onSubmit={(event) => void requestReset(event)}
          >
            <p className="small muted">{t('signin.forgotBody')}</p>
            <div className="field">
              <label htmlFor="signin-forgot-email">{t('signin.email')}</label>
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
              {forgotBusy ? t('signin.forgotSending') : t('signin.forgotSend')}
            </button>
            {forgotNote ? <p className="small muted">{forgotNote}</p> : null}
          </form>
        </details>

        <p className="auth-foot">{t('signin.foot')}</p>
      </div>
    </main>
  )
}
