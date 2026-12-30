import { LanguageSwitch, useT } from './i18n'

/** The link could not be checked. It may still be good, so say that the hub
 * did not answer and let the person try again. */
export function LinkUnreachable({ onRetry }: { onRetry: () => void }) {
  const { t } = useT()
  return (
    <main className="auth-screen">
      <div className="auth-card lang-card">
        <LanguageSwitch />
        <p className="form-error" role="alert">
          {t('error.unreachable')}
        </p>
        <button type="button" className="btn btn-primary" onClick={onRetry}>
          {t('common.tryAgain')}
        </button>
      </div>
    </main>
  )
}
