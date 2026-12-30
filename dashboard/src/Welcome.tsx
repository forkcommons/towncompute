import { useCallback, useState } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, ApiError, UnauthorizedError } from './api'
import { useAuth } from './auth'
import { useLeave } from './lockWarnings'
import { ChatMarkdown } from './ChatMarkdown'
import { LanguageSwitch, useT } from './i18n'
import { useApiData } from './useApiData'

/**
 * The welcome page: every member and guest reads the organization's notice
 * and must choose "I agree" before chatting. They can sign out instead.
 */
export function Welcome() {
  const { lang, t } = useT()
  const { refresh, expire } = useAuth()
  const leaving = useLeave()
  const navigate = useNavigate()
  // A refusal or a fault the hub answered is not the same as no answer at all.
  const [answered, setAnswered] = useState(false)
  const load = useCallback(
    () =>
      api.notice().catch((cause: unknown) => {
        // 502 to 504 are a proxy saying the hub did not answer it.
        setAnswered(cause instanceof ApiError && ![502, 503, 504].includes(cause.status))
        throw cause
      }),
    [],
  )
  const { data, error, loading } = useApiData(load)
  const [busy, setBusy] = useState(false)
  const [saveError, setSaveError] = useState<string | null>(null)

  async function agree() {
    if (!data || busy) return
    setBusy(true)
    setSaveError(null)
    try {
      await api.acceptNotice(data.version)
      await refresh()
      navigate('/chat', { replace: true })
    } catch (cause) {
      // The session ended: go to sign-in; this page comes back after it.
      if (cause instanceof UnauthorizedError) {
        expire()
        return
      }
      // A version change between loading and agreeing is caught here; the
      // page asks the person to read the new text.
      setSaveError(
        cause instanceof ApiError && cause.code === 'notice_version_changed'
          ? t('error.notice_version_changed')
          : t('welcome.error'),
      )
    } finally {
      setBusy(false)
    }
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
        {error ? (
          <p className="error-text" role="alert">
            {t(answered ? 'error.generic' : 'error.unreachable')}
          </p>
        ) : null}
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
            onClick={() => leaving.leave()}
          >
            {t('welcome.signOut')}
          </button>
        </div>
        {leaving.view}
      </div>
    </main>
  )
}
