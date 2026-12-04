import { useId, useState } from 'react'
import type { FormEvent } from 'react'
import { useLocation } from 'react-router-dom'
import { api, ApiError } from './api'
import { en, useT } from './i18n'
import type { MessageKey } from './i18n'
import { MAX_REPORT_CHARS, reportProblemError } from './reportValidation'
import { Modal } from './ui'

/** Turn a refused report into a translated, plain-language message. */
function sendErrorMessage(
  t: ReturnType<typeof useT>['t'],
  cause: unknown,
): string {
  if (cause instanceof ApiError) {
    // A stable service code wins when the service sends one.
    if (cause.code && `error.${cause.code}` in en) {
      return t(`error.${cause.code}` as MessageKey)
    }
    if (cause.status === 429) return t('report.errorRateLimited')
    if (cause.status === 400) return t('report.errorBadRequest')
  }
  return t('report.errorGeneric')
}

/**
 * A small "Report a problem" link and the dialog behind it. Any signed-in
 * person can use it: the member chat page has it in the footer and the staff
 * dashboard has it at the foot of the sidebar.
 */
export function ReportProblem() {
  const location = useLocation()
  const { t } = useT()
  const [open, setOpen] = useState(false)
  const helpId = useId()
  const errorId = useId()

  return (
    <>
      <button
        type="button"
        className="btn-link report-problem-link"
        onClick={() => setOpen(true)}
      >
        {t('report.link')}
      </button>
      {open ? (
        <ReportProblemDialog
          page={location.pathname}
          helpId={helpId}
          errorId={errorId}
          onClose={() => setOpen(false)}
        />
      ) : null}
    </>
  )
}

function ReportProblemDialog({
  page,
  helpId,
  errorId,
  onClose,
}: {
  page: string
  helpId: string
  errorId: string
  onClose: () => void
}) {
  const { t } = useT()
  const [message, setMessage] = useState('')
  const [contactOk, setContactOk] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [sent, setSent] = useState(false)

  async function submit(event: FormEvent) {
    event.preventDefault()
    const problem = reportProblemError(message)
    setError(
      problem
        ? t(problem === 'empty' ? 'report.errorEmpty' : 'report.errorTooLong')
        : null,
    )
    if (problem) return
    setBusy(true)
    try {
      await api.reportProblem({ page, message: message.trim(), contact_ok: contactOk })
      setSent(true)
    } catch (cause) {
      setError(sendErrorMessage(t, cause))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal
      title={t('report.title')}
      onClose={onClose}
      footer={
        sent ? (
          <button type="button" className="btn btn-primary" onClick={onClose}>
            {t('report.close')}
          </button>
        ) : (
          <>
            <button
              type="button"
              className="btn btn-secondary"
              onClick={onClose}
              disabled={busy}
            >
              {t('report.cancel')}
            </button>
            <button
              type="submit"
              form="report-problem-form"
              className="btn btn-primary"
              disabled={busy || !message.trim()}
            >
              {busy ? t('report.sending') : t('report.send')}
            </button>
          </>
        )
      }
    >
      {sent ? (
        <p role="status" className="report-thanks">
          {t('report.thanks')}
        </p>
      ) : (
        <form id="report-problem-form" onSubmit={submit} className="report-form">
          <label htmlFor="report-problem-message">{t('report.label')}</label>
          <textarea
            id="report-problem-message"
            rows={5}
            maxLength={MAX_REPORT_CHARS}
            value={message}
            onChange={(event) => setMessage(event.target.value)}
            aria-describedby={`${helpId}${error ? ` ${errorId}` : ''}`}
            autoFocus
          />
          <p id={helpId} className="muted small">
            {t('report.help')}
          </p>
          <label className="checkbox">
            <input
              type="checkbox"
              checked={contactOk}
              onChange={(event) => setContactOk(event.target.checked)}
            />
            {t('report.contact')}
          </label>
          {error ? (
            <p id={errorId} className="form-error" role="alert">
              {error}
            </p>
          ) : null}
        </form>
      )}
    </Modal>
  )
}
