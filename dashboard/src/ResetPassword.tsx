import { useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import { LockWarning } from './lockWarnings'
import { LanguageSwitch, serviceErrorText, useT } from './i18n'
import { LinkUnreachable } from './LinkUnreachable'
import { PasswordStrength } from './ui'

/** A person opens the one-hour reset link from their email and chooses a new
 * password. Every old session is signed out by the service. */
export function ResetPassword() {
  const { token } = useParams<{ token: string }>()
  const navigate = useNavigate()
  const { t } = useT()
  const { setup } = useAuth()
  const [password, setPassword] = useState('')
  const [confirm, setConfirm] = useState('')
  const [touched, setTouched] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [link, setLink] = useState<'checking' | 'valid' | 'invalid' | 'unreachable'>(
    token ? 'checking' : 'invalid',
  )
  const [attempt, setAttempt] = useState(0)

  const org = setup?.org_name?.trim() || t('org.this')

  useEffect(() => {
    let live = true
    if (!token) return
    api
      .checkToken(token, 'reset')
      .then((result) => {
        if (live) setLink(result.valid ? 'valid' : 'invalid')
      })
      .catch(() => {
        if (live) setLink('unreachable')
      })
    return () => {
      live = false
    }
  }, [token, attempt])

  const errors = {
    password: password.length >= 8 ? '' : t('invite.errPassword'),
    confirm: confirm === password ? '' : t('invite.errConfirm'),
  }
  const valid = Object.values(errors).every((value) => value === '')

  async function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    setError(null)
    if (!valid || !token) return
    setBusy(true)
    try {
      await api.resetPassword(token, password)
      navigate('/signin', { replace: true })
    } catch (cause) {
      setError(serviceErrorText(t, cause, 'reset.error'))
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
          <h1>{t('reset.title')}</h1>
          <p className="form-error" role="alert">
            {t('reset.expired', { org })}
          </p>
        </div>
      </main>
    )
  }

  return (
    <main className="auth-screen">
      <form className="auth-card" onSubmit={(event) => void submit(event)}>
        <LanguageSwitch />
        <div>
          <h1>{t('reset.title')}</h1>
          <p className="intro">{t('reset.intro')}</p>
        </div>
        <LockWarning alert={false} lines={[t('lock.needCodeMembers')]} />

        <div className="field">
          <label htmlFor="reset-password">
            {t('reset.newPassword')}<span className="required">*</span>
          </label>
          <input
            id="reset-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            aria-invalid={touched && errors.password ? 'true' : undefined}
            aria-describedby={
              touched && errors.password
                ? 'password-strength reset-password-error'
                : 'password-strength'
            }
          />
          <PasswordStrength password={password} />
          {touched && errors.password ? (
            <span id="reset-password-error" className="field-error">
              {errors.password}
            </span>
          ) : null}
        </div>

        <div className="field">
          <label htmlFor="reset-confirm">
            {t('reset.newPasswordAgain')}<span className="required">*</span>
          </label>
          <input
            id="reset-confirm"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(event) => setConfirm(event.target.value)}
            aria-invalid={touched && errors.confirm ? 'true' : undefined}
            aria-describedby={
              touched && errors.confirm ? 'reset-confirm-error' : undefined
            }
          />
          {touched && errors.confirm ? (
            <span id="reset-confirm-error" className="field-error">
              {errors.confirm}
            </span>
          ) : null}
        </div>

        {error ? <p className="form-error" role="alert">{error}</p> : null}

        <button type="submit" className="btn btn-primary" disabled={busy}>
          {busy ? t('reset.saving') : t('reset.save')}
        </button>
      </form>
    </main>
  )
}
