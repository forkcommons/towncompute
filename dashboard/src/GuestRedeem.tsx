import { useState } from 'react'
import type { FormEvent } from 'react'
import { useNavigate, useParams } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import { LanguageSwitch, useT } from './i18n'

/** A guest opens their invite code, enters a name and email, and lands signed
 * in on the chat page. */
export function GuestRedeem() {
  const { code = '' } = useParams()
  const { refresh, setup } = useAuth()
  const { t } = useT()
  const navigate = useNavigate()
  const org = setup?.org_name?.trim() || t('org.this')
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const valid = name.trim() !== '' && emailValid && code !== ''

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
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
      setError(
        cause instanceof Error ? cause.message : t('guest.error'),
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <main className="page guest-page">
      <div className="card guest-card">
        <h1>{t('guest.title', { org })}</h1>
        <form className="stack" onSubmit={(event) => void submit(event)}>
          <LanguageSwitch />
          <p className="intro">{t('guest.intro')}</p>
          <div className="field">
            <label htmlFor="guest-name">{t('guest.name')}</label>
            <input
              id="guest-name"
              type="text"
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </div>
          <div className="field">
            <label htmlFor="guest-email">{t('guest.email')}</label>
            <input
              id="guest-email"
              type="email"
              value={email}
              onChange={(event) => setEmail(event.target.value)}
            />
          </div>
          {error ? <p className="form-error">{error}</p> : null}
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? t('guest.redeeming') : t('guest.redeem')}
          </button>
        </form>
      </div>
    </main>
  )
}
