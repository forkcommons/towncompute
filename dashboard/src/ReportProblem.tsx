import { useId, useState } from 'react'
import type { FormEvent } from 'react'
import { useLocation } from 'react-router-dom'
import { api } from './api'
import { MAX_REPORT_CHARS, reportProblemError } from './reportValidation'
import { Modal } from './ui'

/**
 * A small "Report a problem" link and the dialog behind it. Any signed-in
 * person can use it: the member chat page has it in the footer and the staff
 * dashboard has it at the foot of the sidebar.
 */
export function ReportProblem() {
  const location = useLocation()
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
        Report a problem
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
  const [message, setMessage] = useState('')
  const [contactOk, setContactOk] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const [sent, setSent] = useState(false)

  async function submit(event: FormEvent) {
    event.preventDefault()
    const problem = reportProblemError(message)
    setError(problem)
    if (problem) return
    setBusy(true)
    try {
      await api.reportProblem({ page, message: message.trim(), contact_ok: contactOk })
      setSent(true)
    } catch (cause) {
      setError(
        cause instanceof Error && cause.message
          ? cause.message
          : 'Your report could not be sent. Please try again.',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal
      title="Report a problem"
      onClose={onClose}
      footer={
        sent ? (
          <button type="button" className="btn btn-primary" onClick={onClose}>
            Close
          </button>
        ) : (
          <>
            <button
              type="button"
              className="btn btn-secondary"
              onClick={onClose}
              disabled={busy}
            >
              Cancel
            </button>
            <button
              type="submit"
              form="report-problem-form"
              className="btn btn-primary"
              disabled={busy || !message.trim()}
            >
              {busy ? 'Sending…' : 'Send'}
            </button>
          </>
        )
      }
    >
      {sent ? (
        <p role="status" className="report-thanks">
          Thank you. Staff will see your report.
        </p>
      ) : (
        <form id="report-problem-form" onSubmit={submit} className="report-form">
          <label htmlFor="report-problem-message">What went wrong?</label>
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
            Describe the problem. Please do not paste private messages; only
            this text is sent.
          </p>
          <label className="checkbox">
            <input
              type="checkbox"
              checked={contactOk}
              onChange={(event) => setContactOk(event.target.checked)}
            />
            You may contact me about this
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
