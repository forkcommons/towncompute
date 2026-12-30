import { useState } from 'react'
import type { FormEvent } from 'react'
import { useLocation, useNavigate } from 'react-router-dom'
import { api, ApiError, UnauthorizedError } from './api'
import { useAuth } from './auth'
import { LockWarning, useGuestKeyWarning } from './lockWarnings'
import { LanguageSwitch, serviceError, useT } from './i18n'
import { validTwoStepCode } from './securityHelpers'
import { isTwoStepChallenge } from './types'
import type { Me } from './types'

/** One sign-in form for everyone: staff land on the dashboard, members and
 * guests land on the chat page (or the welcome page until they accept the
 * notice). */
export function SignIn() {
  const { signIn, finishTwoStep, setup, forgotPassword, unreachable } = useAuth()
  const { t } = useT()
  const orgTitle = setup?.org_name?.trim() || t('signin.title')
  const navigate = useNavigate()
  const { guard, dialog } = useGuestKeyWarning()
  const [email, setEmail] = useState('')
  const [password, setPassword] = useState('')
  const [guestOpen, setGuestOpen] = useState(false)
  const [code, setCode] = useState('')
  // An accepted staff invite can arrive here still owing the second step.
  const arrived = useLocation().state as { challenge?: string } | null
  const [challenge, setChallenge] = useState<string | null>(arrived?.challenge ?? null)
  const [twoStepCode, setTwoStepCode] = useState('')
  const [error, setError] = useState<string | null>(null)
  const [twoStepError, setTwoStepError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [forgotEmail, setForgotEmail] = useState('')
  const [forgotBusy, setForgotBusy] = useState(false)
  const [forgotNote, setForgotNote] = useState<string | null>(null)

  function lockedMessage(cause: ApiError): string {
    const minutes = cause.minutesLeft ?? 15
    return minutes <= 1
      ? t('signin.lockedOne')
      : t('signin.locked', { minutes })
  }

  async function afterSignIn(user: Me) {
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
  }

  function submit(event: FormEvent) {
    event.preventDefault()
    if (!busy) void guard(email, passwordStep)
  }

  /** A refusal keeps its own words; no answer at all is said as that. */
  function failureText(cause: unknown): string {
    return cause instanceof ApiError && cause.status < 500
      ? serviceError(t, cause.code)
      : t('error.unreachable')
  }

  async function passwordStep() {
    setBusy(true)
    setError(null)
    try {
      const result = await signIn(email, password)
      if (isTwoStepChallenge(result)) {
        // The password was right but no session exists yet.
        setChallenge(result.challenge)
        setPassword('')
        setTwoStepCode('')
        setTwoStepError(null)
        return
      }
      await afterSignIn(result)
    } catch (cause) {
      if (cause instanceof ApiError && cause.code === 'locked') {
        setError(lockedMessage(cause))
      } else if (cause instanceof ApiError && cause.status === 403) {
        // A paused account carries a stable code; the page shows its own words.
        setError(serviceError(t, cause.code))
      } else if (cause instanceof UnauthorizedError) {
        setError(t('signin.badCredentials'))
      } else {
        setError(failureText(cause))
      }
    } finally {
      setBusy(false)
    }
  }

  async function submitTwoStep(event: FormEvent) {
    event.preventDefault()
    if (!challenge || busy) return
    setBusy(true)
    setTwoStepError(null)
    try {
      const user = await finishTwoStep(challenge, twoStepCode.trim())
      await afterSignIn(user)
    } catch (cause) {
      if (cause instanceof ApiError && cause.code === 'locked') {
        setTwoStepError(lockedMessage(cause))
      } else if (cause instanceof ApiError && cause.status === 403) {
        setTwoStepError(serviceError(t, cause.code))
      } else if (cause instanceof ApiError && cause.status === 400) {
        setTwoStepError(t('signin.twoStepExpired'))
        setChallenge(null)
      } else {
        setTwoStepError(failureText(cause))
      }
    } finally {
      setBusy(false)
    }
  }

  function backToPassword() {
    setChallenge(null)
    setTwoStepCode('')
    setTwoStepError(null)
    setError(null)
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

  if (challenge) {
    return (
      <main className="auth-screen">
        <div className="auth-card">
          <div className="auth-lang">
            <LanguageSwitch />
          </div>
          <form
            className="stack"
            onSubmit={(event) => void submitTwoStep(event)}
          >
            <div>
              <h1>{t('signin.twoStepTitle')}</h1>
              <p className="intro">{t('signin.twoStepIntro')}</p>
            </div>
            <div className="field">
              <label htmlFor="signin-two-step">
                {t('signin.twoStepCode')}
              </label>
              <input
                id="signin-two-step"
                name="two-step-code"
                type="text"
                inputMode="numeric"
                autoComplete="one-time-code"
                autoFocus
                value={twoStepCode}
                onChange={(event) => setTwoStepCode(event.target.value)}
                required
              />
            </div>
            {twoStepError ? (
              <p className="form-error" role="alert">
                {twoStepError}
              </p>
            ) : null}
            <button
              type="submit"
              className="btn btn-primary"
              disabled={busy || !validTwoStepCode(twoStepCode)}
            >
              {busy ? t('signin.twoStepChecking') : t('signin.twoStepSubmit')}
            </button>
            <button
              type="button"
              className="btn-link"
              onClick={backToPassword}
            >
              {t('signin.back')}
            </button>
          </form>
        </div>
      </main>
    )
  }

  return (
    <main className="auth-screen">
      <div className="auth-card">
        <div className="auth-lang">
          <LanguageSwitch />
        </div>
        <form className="stack" onSubmit={submit}>
          <div>
            <h1>{orgTitle}</h1>
            <p className="intro">{t('signin.intro')}</p>
          </div>
          {unreachable && !error ? (
            <p className="form-error" role="alert">
              {t('error.unreachable')}
            </p>
          ) : null}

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

        <details className="details" open={forgotPassword}>
          <summary>{t('signin.forgotSummary')}</summary>
          <form
            className="stack invite-code"
            onSubmit={(event) => void requestReset(event)}
          >
            <p className="small muted">{t('signin.forgotBody')}</p>
            <LockWarning alert={false} lines={[t('lock.needCodeMembers')]} />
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
        {dialog}
      </div>
    </main>
  )
}
