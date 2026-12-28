import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import { useGuestKeyWarning } from './lockWarnings'
import { LanguageSwitch, serviceErrorText, useT } from './i18n'

/** A guest opens their invite code, enters a name and email, and lands signed
 * in on the chat page. */
export function GuestRedeem() {
  const { code = '' } = useParams()
  const { refresh, setup } = useAuth()
  const { t } = useT()
  const navigate = useNavigate()
  const { guard, dialog } = useGuestKeyWarning()
  const org = setup?.org_name?.trim() || t('org.this')
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [busy, setBusy] = useState(false)
  const [touched, setTouched] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const nameError = name.trim() === '' ? t('guest.errName') : ''
  const emailError = emailValid ? '' : t('guest.errEmail')
  const valid = name.trim() !== '' && emailValid && code !== ''

  function submit(event: FormEvent) {
    event.preventDefault()
    setTouched(true)
    if (valid && !busy) void guard(email, redeem)
  }

  async function redeem() {
    setBusy(true)
    setError(null)
    try {
      await api.redeemGuest({
        code,
        name: name.trim(),
        email: email.trim(),
      })
      await refresh()
      navigate('/chat', { replace: true })
    } catch (cause) {
      setError(serviceErrorText(t, cause, 'guest.error'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="page guest-page">
      <div className="card guest-card">
        <h1>{t('guest.title', { org })}</h1>
        <form className="stack" onSubmit={submit}>
          <LanguageSwitch />
          <p className="intro">{t('guest.intro')}</p>
          <div className="field">
            <label htmlFor="guest-name">{t('guest.name')}</label>
            <input
              id="guest-name"
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
              onBlur={() => setTouched(true)}
              aria-invalid={touched && nameError ? 'true' : undefined}
              aria-describedby={touched && nameError ? 'guest-name-error' : undefined}
            />
            {touched && nameError ? (
              <span id="guest-name-error" className="field-error">
                {nameError}
              </span>
            ) : null}
          </div>
          <div className="field">
            <label htmlFor="guest-email">{t('guest.email')}</label>
            <input
              id="guest-email"
              type="email"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
              onBlur={() => setTouched(true)}
              aria-invalid={touched && emailError ? 'true' : undefined}
              aria-describedby={touched && emailError ? 'guest-email-error' : undefined}
            />
            {touched && emailError ? (
              <span id="guest-email-error" className="field-error">
                {emailError}
              </span>
            ) : null}
          </div>
          {error ? <p className="form-error" role="alert">{error}</p> : null}
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? t('guest.redeeming') : t('guest.redeem')}
          </button>
        </form>
        {dialog}
      </div>
    </main>
  )
}
