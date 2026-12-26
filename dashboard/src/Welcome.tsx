import { useCallback, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, ApiError } from './api'
import { useAuth } from './auth'
import { GuestSignOutWarning } from './ChatKeyGate'
import { hasChatKey } from './chatLock'
import { ChatMarkdown } from './ChatMarkdown'
import { LanguageSwitch, useT } from './i18n'
import { useApiData } from './useApiData'

/**
 * The welcome page: every member and guest reads the organization's notice
 * and must choose "I agree" before chatting. They can sign out instead.
 */
export function Welcome() {
  const { lang, t } = useT()
  const { me, refresh, signOut } = useAuth()
  const navigate = useNavigate()
  const load = useCallback(() => api.notice(), [])
  const { data, error, loading } = useApiData(load)
  const [busy, setBusy] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)
  const [warnGuest, setWarnGuest] = useState(false)

  async function agree() {
    if (!data || busy) return
    setBusy(true)
    setSaveError(null)
    try {
      await api.acceptNotice(data.version)
      await refresh()
      navigate('/chat', { replace: true })
    } catch (cause) {
      // A version change between loading and agreeing is caught here; the
      // page asks the person to read the new text.
      setSaveError(
        cause instanceof ApiError && cause.code === 'notice_version_changed'
          ? cause.message
          : t('welcome.error'),
      )
    } finally {
      setBusy(false)
    }
  }

  async function leave() {
    await signOut()
    navigate('/signin', { replace: true })
  }

  return (
    <main className="page welcome-page">
      <div className="card stack welcome-card">
        <div className="welcome-head">
          <h1>{t('welcome.title')}</h1>
          <LanguageSwitch />
        </div>
        <p className="intro">{t('welcome.intro')}</p>
        {loading && !data ? <p className="muted">{t('common.loading')}</p> : null}
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {data ? (
          <div
            className="notice-body"
            tabIndex={0}
            role="region"
            aria-label={t('welcome.title')}
          >
            <ChatMarkdown content={lang === 'es' ? data.es : data.en} />
          </div>
        ) : null}
        {saveError ? (
          <p className="form-error" role="alert">
            {saveError}
          </p>
        ) : null}
        <div className="btn-row">
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || !data}
            onClick={() => void agree()}
          >
            {busy ? t('welcome.saving') : t('welcome.agree')}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => {
              if (me?.role === 'guest' && hasChatKey(me.id)) setWarnGuest(true)
              else void leave()
            }}
          >
            {t('welcome.signOut')}
          </button>
        </div>
      </div>
      {warnGuest ? (
        <GuestSignOutWarning
          onCancel={() => setWarnGuest(false)}
          onSignOut={() => void leave()}
        />
      ) : null}
    </main>
  )
}
