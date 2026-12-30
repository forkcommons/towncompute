import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api, ApiError } from './api'
import { useAuth } from './auth'
import { LockWarning, useGuestKeyWarning } from './lockWarnings'
import { LanguageSwitch, serviceErrorText, useT } from './i18n'
import { isTwoStepChallenge } from './types'
import { LinkUnreachable } from './LinkUnreachable'
import { PasswordStrength } from './ui'

/** A staff invite link. The page checks the link before showing any form. */
export function AcceptInvite() {
  const { token } = useParams<{ token: string }>()
  const { acceptInvite, setup } = useAuth()
  const { t } = useT()
  const navigate = useNavigate()
  const [name, setName] = useState('')
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [link, setLink] = useState<'checking' | 'valid' | 'invalid' | 'unreachable'>(
    token ? 'checking' : 'invalid',
  )
  const [attempt, setAttempt] = useState(0)

  // Who the link is for, and whether their old chats need a backup code.
  const [invited, setInvited] = useState<{ email?: string; has_lock?: boolean }>({})
  const { guard, dialog } = useGuestKeyWarning()

  const org = setup?.org_name?.trim() || t('org.this')

  useEffect(() => {
    let live = true
    if (!token) return
    api
      .checkToken(token, 'staff')
      .then((result) => {
        if (!live) return
        setLink(result.valid ? 'valid' : 'invalid')
        setInvited(result)
      })
      .catch(() => {
        if (live) setLink('unreachable')
      })
    return () => {
      live = false
    }
  }, [token, attempt])

  const errors = {
    name: name.trim() ? '' : t('invite.errName'),
    password: password.length >= 8 ? '' : t('invite.errPassword'),
    confirm: confirm === password ? '' : t('invite.errConfirm'),
  }
  const valid = Object.values(errors).every((value) => value === '')

  function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    setError(null)
    if (valid && !busy) void guard(invited.email ?? '', accept)
  }

  async function accept() {
    if (!token) return
    setBusy(true)
    try {
      const result = await acceptInvite(token, name.trim(), password)
      if (isTwoStepChallenge(result)) {
        navigate('/signin', { replace: true, state: { challenge: result.challenge } })
      } else {
        navigate('/activity', { replace: true })
      }
    } catch (cause) {
      setError(
        cause instanceof ApiError && cause.status === 409
          ? // The hub sends this status for two things and no code for either.
            t(cause.message.startsWith('This is the only admin') ? 'invite.onlyAdmin' : 'invite.shutOut')
          : serviceErrorText(t, cause, 'invite.error'),
      )
    } finally {
      setBusy(false)
    }
  }

  if (link === 'checking') {
    return (
      <main className="auth-screen">
        <div className="auth-card lang-card">
          <LanguageSwitch />
          <p className="loading">{t('link.checking')}</p>
        </div>
      </main>
    )
  }

  if (link === 'unreachable') {
    return (
      <LinkUnreachable
        onRetry={() => {
          setLink('checking')
          setAttempt((count) => count + 1)
        }}
      />
    )
  }

  if (link === 'invalid') {
    return (
      <main className="auth-screen">
        <div className="auth-card lang-card">
          <LanguageSwitch />
          <h1>{t('invite.staffTitle', { org })}</h1>
          <p className="form-error" role="alert">
            {t('invite.expired', { org })}
          </p>
        </div>
      </main>
    )
  }

  return (
    <main className="auth-screen">
      <form
        className="auth-card auth-card-lang"
        onSubmit={submit}
      >
        <LanguageSwitch />
        <div>
          <h1>{t('invite.staffTitle', { org })}</h1>
          <p className="intro">{t('invite.staffIntro')}</p>
        </div>
        {invited.has_lock ? (
          <LockWarning alert={false} lines={[t('invite.hasLock')]} />
        ) : null}

        <div className="field">
          <label htmlFor="invite-name">
            {t('invite.name')}<span className="required">*</span>
          </label>
          <input
            id="invite-name"
            type="text"
            autoComplete="name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            aria-invalid={touched && errors.name ? 'true' : undefined}
            aria-describedby={
              touched && errors.name ? 'invite-name-error' : undefined
            }
          />
          {touched && errors.name ? (
            <span id="invite-name-error" className="field-error">
              {errors.name}
            </span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="invite-password">
            {t('invite.password')}<span className="required">*</span>
          </label>
          <input
            id="invite-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            aria-invalid={touched && errors.password ? 'true' : undefined}
            aria-describedby={
              touched && errors.password
                ? 'password-strength invite-password-error'
                : 'password-strength'
            }
          />
          <PasswordStrength password={password} />
          {touched && errors.password ? (
            <span id="invite-password-error" className="field-error">
              {errors.password}
            </span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="invite-confirm">
            {t('invite.passwordAgain')}<span className="required">*</span>
          </label>
          <input
            id="invite-confirm"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(event) => setConfirm(event.target.value)}
            aria-invalid={touched && errors.confirm ? 'true' : undefined}
            aria-describedby={
              touched && errors.confirm ? 'invite-confirm-error' : undefined
            }
          />
          {touched && errors.confirm ? (
            <span id="invite-confirm-error" className="field-error">
              {errors.confirm}
            </span>
          ) : null}
        </div>

        {error ? <p className="form-error" role="alert">{error}</p> : null}

        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? t('invite.joining') : t('invite.create')}
        </button>
        {dialog}
      </form>
    </main>
  )
}
