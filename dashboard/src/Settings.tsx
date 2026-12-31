import { useCallback, useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { Link } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import { RESTART_HOW } from './restart'
import { NO_HTTPS_WARNING } from './setupSteps'
import { AutomaticHttpsForm } from './AutomaticHttps'
import { ChatMarkdown } from './ChatMarkdown'
import { bytes, when } from './format'
import {
  deleteWarning,
  goneSummary,
  goneWarning,
  lockSummary,
  parseDays,
  retentionSummary,
} from './records'
import { strataFormValid } from './strata'
import { Modal, PageHead, Pill } from './ui'
import { AgentAccessSection } from './AgentAccess'
import { SupportSection } from './Support'
import { UpdatesSection } from './Updates'
import { useApiData } from './useApiData'
import type {
  AdminNotice,
  BackupRow,
  BackupSettings,
  EmailSettings,
  RecordsPreview,
  RecordsSettings,
  StrataSettings,
} from './types'

type Security = EmailSettings['security']

/** The notice every member and guest accepts at first sign-in. */
function NoticeSection({ initial }: { initial: AdminNotice }) {
  const [en, setEn] = useState(initial.en)
  const [es, setEs] = useState(initial.es)
  const [version, setVersion] = useState(initial.version)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)

  async function save(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setError(null)
    setNote(null)
    try {
      const saved = await api.saveNotice(en, es)
      setEn(saved.en)
      setEs(saved.es)
      setVersion(saved.version)
      setNote(
        'Saved. Members will be asked to accept the new version at their next sign-in.',
      )
    } catch (cause) {
      setError(
        cause instanceof Error
          ? cause.message
          : 'The notice could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="notice-heading">
      <div>
        <h2 id="notice-heading">Notice for members</h2>
        <p className="muted small">
          Every member and guest reads this before their first chat and must
          agree. Save a new version and everyone is asked again at their next
          sign-in. This is a template: have your organization&apos;s lawyer or
          records officer review this text. Saving does not give legal advice.
        </p>
        <p className="muted small">Version {version}.</p>
      </div>
      <p className="field-help">
        Use # for a heading, ** ** for bold. The preview shows the result.
      </p>
      <form className="stack" id="notice-form" onSubmit={(event) => void save(event)}>
        <div className="field">
          <label htmlFor="notice-en">English</label>
          <textarea
            id="notice-en"
            rows={14}
            value={en}
            onChange={(event) => setEn(event.target.value)}
          />
          <span className="field-help">Preview</span>
          <div className="notice-preview" data-testid="notice-preview-en">
            <ChatMarkdown content={en} />
          </div>
        </div>
        <div className="field">
          <label htmlFor="notice-es">Español</label>
          <textarea
            id="notice-es"
            rows={14}
            value={es}
            onChange={(event) => setEs(event.target.value)}
          />
          <span className="field-help">Vista previa / Preview</span>
          <div className="notice-preview" data-testid="notice-preview-es">
            <ChatMarkdown content={es} />
          </div>
        </div>
        {error ? <p className="form-error" role="alert">{error}</p> : null}
        {note ? (
          <p className="small" role="status">
            {note}
          </p>
        ) : null}
        <div className="btn-row">
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || !en.trim() || !es.trim()}
          >
            {busy ? 'Saving…' : 'Save the notice'}
          </button>
        </div>
      </form>
    </section>
  )
}

function NoticeLoader() {
  const load = useCallback(() => api.adminNotice(), [])
  const { data, error, loading } = useApiData(load)
  if (!data) {
    return (
      <section className="card stack" aria-labelledby="notice-heading">
        <h2 id="notice-heading">Notice for members</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }
  return <NoticeSection initial={data} />
}

function EmailSection({ initial }: { initial: EmailSettings }) {
  const [server, setServer] = useState(initial.server ?? '')
  const [port, setPort] = useState(String(initial.port || 587))
  const [security, setSecurity] = useState<Security>(initial.security)
  const [username, setUsername] = useState(initial.username ?? '')
  const [password, setPassword] = useState('')
  const [passwordSet, setPasswordSet] = useState(initial.password_set)
  const [fromAddress, setFromAddress] = useState(initial.from_address ?? '')
  const [fromName, setFromName] = useState(initial.from_name ?? '')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [testTo, setTestTo] = useState('')
  const [testBusy, setTestBusy] = useState(false)
  const [testResult, setTestResult] = useState<string | null>(null)
  const [provider, setProvider] = useState<'gmail' | 'microsoft' | 'other'>(() => {
    const name = (initial.server ?? '').toLowerCase()
    if (name.includes('gmail')) return 'gmail'
    if (name.includes('office365') || name.includes('outlook')) return 'microsoft'
    return 'other'
  })

  function chooseProvider(next: 'gmail' | 'microsoft' | 'other') {
    setProvider(next)
    if (next === 'gmail') {
      setServer('smtp.gmail.com')
      setPort('587')
      setSecurity('starttls')
    } else if (next === 'microsoft') {
      setServer('smtp.office365.com')
      setPort('587')
      setSecurity('starttls')
    }
  }

  const portNumber = Number.parseInt(port, 10)
  const portValid = Number.isInteger(portNumber) && portNumber >= 1 && portNumber <= 65535
  const addressValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(fromAddress.trim())
  const valid = server.trim() !== '' && portValid && addressValid

  async function save(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    setNote(null)
    try {
      const saved = await api.saveEmailSettings({
        server: server.trim(),
        port: portNumber,
        security,
        username: username.trim() || undefined,
        password: password || undefined,
        from_address: fromAddress.trim(),
        from_name: fromName.trim() || undefined,
      })
      setPassword('')
      setPasswordSet(saved.password_set)
      setNote('Email settings saved.')
    } catch (cause) {
      setError(
        cause instanceof Error
          ? cause.message
          : 'The email settings could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  async function sendTest(event: FormEvent) {
    event.preventDefault()
    if (testBusy) return
    setTestBusy(true)
    setTestResult(null)
    try {
      const result = await api.testEmail(testTo.trim())
      setTestResult(
        result.ok
          ? `Test email sent to ${testTo.trim()}.`
          : `The test email did not go out: ${result.error ?? 'unknown error'}`,
      )
    } catch (cause) {
      setTestResult(
        cause instanceof Error ? cause.message : 'The test email could not be sent',
      )
    } finally {
      setTestBusy(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="email-heading">
      <div>
        <h2 id="email-heading">Email</h2>
        <p className="muted small">
          Invites and password reset links can be sent by email. Until a mail
          server and a from address are set, staff copy the links and send them
          themselves.
        </p>
        {!initial.configured ? (
          <p className="muted small">
            Email is not set up. Copy the link and send it yourself.
          </p>
        ) : null}
      </div>

      <form className="stack" id="email-form" onSubmit={(event) => void save(event)}>
        <div className="field">
          <label htmlFor="email-provider">My email is with</label>
          <select
            id="email-provider"
            value={provider}
            onChange={(event) =>
              chooseProvider(event.target.value as 'gmail' | 'microsoft' | 'other')
            }
          >
            <option value="gmail">Gmail</option>
            <option value="microsoft">Microsoft 365</option>
            <option value="other">Other</option>
          </select>
          {provider === 'gmail' ? (
            <span className="field-help">
              Gmail needs an App Password.{' '}
              <a
                href="https://support.google.com/accounts/answer/185833"
                target="_blank"
                rel="noreferrer noopener"
              >
                How to make one
              </a>
              . The mail server and port are filled in for you.
            </span>
          ) : provider === 'microsoft' ? (
            <span className="field-help">
              The mail server and port are filled in for you.
            </span>
          ) : null}
        </div>
        {provider === 'other' ? (
          <>
            <div className="field">
              <label htmlFor="email-server">
                Mail server<span className="required">*</span>
              </label>
              <input
                id="email-server"
                type="text"
                autoComplete="off"
                value={server}
                onChange={(event) => setServer(event.target.value)}
                placeholder="smtp.example.org"
              />
            </div>
            <div className="field">
              <label htmlFor="email-port">
                Port<span className="required">*</span>
              </label>
              <input
                id="email-port"
                type="number"
                inputMode="numeric"
                min="1"
                max="65535"
                value={port}
                onChange={(event) => setPort(event.target.value)}
                aria-invalid={port !== '' && !portValid ? 'true' : undefined}
              />
              {port !== '' && !portValid ? (
                <span className="field-error">Enter a port between 1 and 65535.</span>
              ) : null}
            </div>
            <div className="field">
              <label htmlFor="email-security">Security</label>
              <select
                id="email-security"
                value={security}
                onChange={(event) => setSecurity(event.target.value as Security)}
              >
                <option value="starttls">STARTTLS (usual for port 587)</option>
                <option value="tls">TLS (usual for port 465)</option>
                <option value="none">None (not recommended)</option>
              </select>
            </div>
          </>
        ) : (
          <p className="muted small">
            Server: {server}, port {port},{' '}
            {security === 'starttls' ? 'STARTTLS' : security === 'tls' ? 'TLS' : 'no security'}.
          </p>
        )}
        <div className="field">
          <label htmlFor="email-username">User name (optional)</label>
          <input
            id="email-username"
            type="text"
            autoComplete="off"
            value={username}
            onChange={(event) => setUsername(event.target.value)}
          />
        </div>
        <div className="field">
          <label htmlFor="email-password">Password</label>
          <input
            id="email-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={passwordSet ? 'Saved — leave blank to keep it' : 'Optional'}
          />
          {passwordSet ? (
            <span className="field-help">A password is saved.</span>
          ) : null}
        </div>
        <div className="field">
          <label htmlFor="email-from">
            From address<span className="required">*</span>
          </label>
          <input
            id="email-from"
            type="email"
            autoComplete="off"
            value={fromAddress}
            onChange={(event) => setFromAddress(event.target.value)}
            placeholder="ai@example.org"
            aria-invalid={fromAddress !== '' && !addressValid ? 'true' : undefined}
          />
          {fromAddress !== '' && !addressValid ? (
            <span className="field-error">Enter a valid email address.</span>
          ) : null}
        </div>
        <div className="field">
          <label htmlFor="email-from-name">From name (optional)</label>
          <input
            id="email-from-name"
            type="text"
            autoComplete="off"
            value={fromName}
            onChange={(event) => setFromName(event.target.value)}
            placeholder="Your organization"
          />
        </div>
        {error ? <p className="form-error" role="alert">{error}</p> : null}
        {note ? (
          <p className="muted small" role="status">
            {note}
          </p>
        ) : null}
        <div className="btn-row">
          <button type="submit" className="btn btn-primary" disabled={busy || !valid}>
            {busy ? 'Saving…' : 'Save email settings'}
          </button>
        </div>
      </form>

      <form className="stack" onSubmit={(event) => void sendTest(event)}>
        <h3>Send a test email</h3>
        <div className="field">
          <label htmlFor="email-test-to">Send to</label>
          <input
            id="email-test-to"
            type="email"
            autoComplete="off"
            value={testTo}
            onChange={(event) => setTestTo(event.target.value)}
          />
        </div>
        <div className="btn-row">
          <button
            type="submit"
            className="btn btn-secondary"
            disabled={testBusy || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(testTo.trim())}
          >
            {testBusy ? 'Sending…' : 'Send a test email'}
          </button>
        </div>
        {testResult ? (
          <p className="muted small" role="status">
            {testResult}
          </p>
        ) : null}
      </form>
    </section>
  )
}

/** Records rules: keep chat text or not, and for how long. */
function RecordsSection() {
  const load = useCallback(() => api.recordsSettings(), [])
  const { data, error, loading, reload } = useApiData(load)

  if (!data) {
    return (
      <section className="card stack" aria-labelledby="records-heading">
        <h2 id="records-heading">Records</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }
  return <RecordsBody initial={data} reload={reload} />
}

/** Unlocked chats of people who can no longer sign in, and their delete. */
function GoneChats({
  people,
  chats,
  reload,
}: {
  people: number
  chats: number
  reload: () => void
}) {
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const summary = goneSummary(people, chats)

  async function remove() {
    setConfirming(false)
    setBusy(true)
    setError(null)
    try {
      const { deleted_chats } = await api.deleteUnlockedChats(chats)
      setNote(
        `Deleted ${deleted_chats} ${deleted_chats === 1 ? 'chat' : 'chats'}. It is in the records log.`,
      )
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'The chats could not be deleted',
      )
    } finally {
      setBusy(false)
      // The number may have changed, so show the true one.
      reload()
    }
  }

  return (
    <>
      {summary ? (
        <>
          <p className="small" data-testid="records-gone">
            {summary}
          </p>
          <button
            type="button"
            className="btn btn-danger btn-sm"
            disabled={busy}
            onClick={() => setConfirming(true)}
          >
            {busy ? 'Deleting…' : 'Delete these chats'}
          </button>
        </>
      ) : null}
      {note ? <p className="notice" role="status">{note}</p> : null}
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      {confirming ? (
        <Modal
          title="Delete these chats?"
          onClose={() => setConfirming(false)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirming(false)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                onClick={() => void remove()}
              >
                Delete {chats} {chats === 1 ? 'chat' : 'chats'} forever
              </button>
            </>
          }
        >
          <p>{goneWarning(people, chats)}</p>
        </Modal>
      ) : null}
    </>
  )
}

function RecordsBody({
  initial,
  reload,
}: {
  initial: RecordsSettings
  reload: () => void
}) {
  const [keep, setKeep] = useState(initial.keep_chat_history)
  const [daysText, setDaysText] = useState(
    initial.retention_days === null ? '' : String(initial.retention_days),
  )
  const [busy, setBusy] = useState(false)
  const [formError, setFormError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  const [pending, setPending] = useState<RecordsPreview | null>(null)

  async function save(confirmed: boolean) {
    const days = parseDays(daysText)
    if (days === 'invalid') {
      setFormError('Enter a whole number of days, 1 or more, or leave it empty.')
      return
    }
    setBusy(true)
    setFormError(null)
    setNote(null)
    try {
      if (!confirmed) {
        const preview = await api.previewRecords(keep, days)
        if (preview.chats > 0) {
          setPending(preview)
          return
        }
      }
      const saved = await api.saveRecordsSettings(keep, days, confirmed)
      setKeep(saved.keep_chat_history)
      setDaysText(
        saved.retention_days === null ? '' : String(saved.retention_days),
      )
      setPending(null)
      setNote(
        saved.deleted_chats > 0
          ? `Saved. ${saved.deleted_chats} ${
              saved.deleted_chats === 1 ? 'chat was' : 'chats were'
            } deleted.`
          : 'Saved.',
      )
      reload()
    } catch (cause) {
      setFormError(
        cause instanceof Error
          ? cause.message
          : 'The records settings could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  const days = parseDays(daysText)
  return (
    <section className="card stack" aria-labelledby="records-heading">
      <div>
        <h2 id="records-heading">Records</h2>
        <p className="muted small">
          These settings follow your organization&apos;s records rules. Decide
          them with your records officer or lawyer. This screen gives settings,
          not legal advice.
        </p>
        <p className="muted small">
          <strong>Chat text</strong> is the questions and answers. Usage counts
          and receipts are separate: they are always kept, because they are the
          organization&apos;s billing records.
        </p>
        <p className="small" data-testid="records-summary">
          {retentionSummary(keep, days === 'invalid' ? null : days)}
        </p>
        <p className="small" data-testid="records-locked">
          {lockSummary(initial.people_not_locked ?? 0)}
        </p>
        <GoneChats
          people={initial.people_gone_not_locked ?? 0}
          chats={initial.chats_gone_not_locked ?? 0}
          reload={reload}
        />
      </div>

      <form
        className="stack"
        id="records-form"
        onSubmit={(event) => {
          event.preventDefault()
          void save(false)
        }}
      >
        <div className="field field-inline">
          <label htmlFor="records-keep">Keep chat history</label>
          <input
            id="records-keep"
            type="checkbox"
            checked={keep}
            onChange={(event) => setKeep(event.target.checked)}
          />
          <span className="field-help">
            When off, new chats are not stored. Existing chats are deleted when
            you save, after a confirmation.
          </span>
        </div>
        <div className="field">
          <label htmlFor="records-days">Delete chats with no new question for (days)</label>
          <input
            id="records-days"
            type="number"
            inputMode="numeric"
            min="1"
            step="1"
            value={daysText}
            onChange={(event) => setDaysText(event.target.value)}
            aria-invalid={days === 'invalid' ? 'true' : undefined}
            aria-describedby="records-days-help"
          />
          <span className="field-help" id="records-days-help">
            Leave empty to keep chats until someone deletes them. The service
            checks every hour. Reading a chat does not count. Minimum 1 day.
          </span>
          {days === 'invalid' ? (
            <span className="field-error">
              Enter a whole number of days, 1 or more.
            </span>
          ) : null}
        </div>
        {formError ? <p className="form-error" role="alert">{formError}</p> : null}
        {note ? (
          <p className="small" role="status" data-testid="records-note">
            {note}
          </p>
        ) : null}
        <div className="btn-row">
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || days === 'invalid'}
          >
            {busy ? 'Saving…' : 'Save records settings'}
          </button>
          <Link className="btn btn-secondary" to="/records">
            Open the records log
          </Link>
        </div>
      </form>

      {pending ? (
        <Modal
          title="Delete chats and save?"
          onClose={() => setPending(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPending(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => void save(true)}
              >
                {busy ? 'Deleting…' : 'Delete and save'}
              </button>
            </>
          }
        >
          <p>{deleteWarning(pending)}</p>
        </Modal>
      ) : null}
    </section>
  )
}

function BackupsSection() {
  const load = useCallback(async () => {
    const [settings, backups] = await Promise.all([
      api.backupSettings(),
      api.backups(),
    ])
    return { settings, backups }
  }, [])
  const { data, error, loading, reload } = useApiData(load)

  if (!data) {
    return (
      <section className="card stack" aria-labelledby="backups-heading">
        <h2 id="backups-heading">Backups</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }
  return (
    <BackupsBody
      initial={data.settings}
      backups={data.backups}
      error={error}
      reload={reload}
    />
  )
}

function BackupsBody({
  initial,
  backups,
  error,
  reload,
}: {
  initial: BackupSettings
  backups: BackupRow[]
  error: string | null
  reload: () => void
}) {
  const [folder, setFolder] = useState(initial.folder ?? '')
  const [keepDays, setKeepDays] = useState(String(initial.keep_days))
  const [dailyTime, setDailyTime] = useState(initial.daily_time)
  const [enabled, setEnabled] = useState(initial.enabled)
  const [busy, setBusy] = useState(false)
  const [notice, setNotice] = useState<string | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const [running, setRunning] = useState(false)
  const [checking, setChecking] = useState<string | null>(null)
  const [checkResults, setCheckResults] = useState<Record<string, string>>({})

  async function save(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    const days = Number.parseInt(keepDays, 10)
    if (!Number.isInteger(days) || days < 1 || days > 365) {
      setFormError('Keep backups for between 1 and 365 days.')
      return
    }
    if (!/^\d{2}:\d{2}$/.test(dailyTime)) {
      setFormError('The backup time must look like 02:30.')
      return
    }
    setBusy(true)
    setFormError(null)
    setNotice(null)
    try {
      await api.saveBackupSettings({
        folder: folder.trim() || null,
        keep_days: days,
        daily_time: dailyTime,
        enabled,
      })
      setNotice('Backup settings saved.')
      reload()
    } catch (cause) {
      setFormError(
        cause instanceof Error
          ? cause.message
          : 'The backup settings could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  async function runNow() {
    if (running) return
    setRunning(true)
    setNotice(null)
    try {
      const row = await api.runBackup()
      setNotice(row.message ?? (row.ok ? 'Backup finished.' : 'The backup failed.'))
    } catch (cause) {
      setNotice(cause instanceof Error ? cause.message : 'The backup did not run')
    } finally {
      setRunning(false)
      reload()
    }
  }

  async function check(row: BackupRow) {
    setChecking(row.id)
    try {
      const result = await api.checkBackup(row.id)
      setCheckResults((current) => ({ ...current, [row.id]: result.message }))
    } catch (cause) {
      setCheckResults((current) => ({
        ...current,
        [row.id]:
          cause instanceof Error ? cause.message : 'The backup could not be checked',
      }))
    } finally {
      setChecking(null)
    }
  }

  return (
    <section className="card stack" aria-labelledby="backups-heading">
      <div>
        <h2 id="backups-heading">Backups</h2>
        <p className="muted small">
          A copy of the database is made every night into the folder you choose.
          Once a day, copies this hub made that are older than the number of days
          you set are deleted. The newest copy that can be read is always kept.
          Files this hub did not make are never deleted. System status says if old
          copies are not being cleaned up.
        </p>
        {!initial.folder ? (
          <p className="muted small">
            Backups are not set up yet. Choose a folder to start them.
          </p>
        ) : null}
      </div>

      <form className="stack" id="backup-form" onSubmit={(event) => void save(event)}>
        <div className="field">
          <label htmlFor="backup-folder">Backup folder</label>
          <input
            id="backup-folder"
            type="text"
            autoComplete="off"
            value={folder}
            onChange={(event) => setFolder(event.target.value)}
            placeholder="A folder on the hub computer"
          />
          <span className="field-help">
            A folder on the computer that runs TownCompute, for example
            D:\TownCompute backups on Windows, /mnt/backup/towncompute on Linux,
            or /Volumes/Backup/towncompute on a Mac.
          </span>
        </div>
        <div className="field">
          <label htmlFor="backup-keep-days">Keep backups for (days)</label>
          <input
            id="backup-keep-days"
            type="number"
            inputMode="numeric"
            min="1"
            max="365"
            value={keepDays}
            onChange={(event) => setKeepDays(event.target.value)}
          />
        </div>
        <div className="field">
          <label htmlFor="backup-daily-time">Back up every day at</label>
          <input
            id="backup-daily-time"
            type="time"
            value={dailyTime}
            onChange={(event) => setDailyTime(event.target.value)}
          />
        </div>
        <div className="field field-inline">
          <label htmlFor="backup-enabled">Nightly backups</label>
          <input
            id="backup-enabled"
            type="checkbox"
            checked={enabled}
            onChange={(event) => setEnabled(event.target.checked)}
          />
        </div>
        {formError ? <p className="form-error" role="alert">{formError}</p> : null}
        <div className="btn-row">
          <button type="submit" className="btn btn-primary" disabled={busy}>
            {busy ? 'Saving…' : 'Save backup settings'}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={running || !initial.folder}
            onClick={() => void runNow()}
          >
            {running ? 'Backing up…' : 'Back up now'}
          </button>
        </div>
        {notice ? (
          <p className="small" role="status">
            {notice}
          </p>
        ) : null}
      </form>

      <div className="notice notice-warning" role="note">
        <strong>Backups do not include your secret key. Save the key file now.</strong>
        <p>
          The key file is named <code>hub.env</code>. It is on the computer that
          runs TownCompute:
        </p>
        <ul>
          <li>Windows: <code>C:\ProgramData\TownCompute\config\hub.env</code></li>
          <li>Linux: <code>/etc/towncompute/hub.env</code></li>
          <li>Mac: <code>/usr/local/etc/towncompute/hub.env</code></li>
        </ul>
        <p>
          Opening it needs an administrator of that computer. Copy it to a safe
          place, such as a USB drive kept locked away. Without it, a restored
          system needs the backup service keys and the email password entered
          again.
        </p>
      </div>

      <div>
        <h3>Saved backups</h3>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {backups.length === 0 ? (
          <p className="muted">There are no backups yet.</p>
        ) : null}
        {backups.length > 0 ? (
          <div className="table-scroll">
            <table className="responsive-table">
              <thead>
                <tr>
                  <th>Date</th>
                  <th>Size</th>
                  <th>Result</th>
                  <th>
                    <span className="visually-hidden">Actions</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {backups.map((row) => (
                  <tr key={row.id}>
                    <td data-label="Date">
                      {when(row.finished_at ?? row.started_at)}
                      <details className="guest-code-details">
                        <summary className="small muted">File name</summary>
                        <span className="mono small">{row.file_name}</span>
                      </details>
                    </td>
                    <td data-label="Size">{bytes(row.size_bytes)}</td>
                    <td data-label="Result">
                      <Pill tone={row.ok ? 'ready' : 'danger'}>
                        {row.ok ? 'Finished' : 'Failed'}
                      </Pill>
                      {row.message && !row.ok ? (
                        <p className="muted small">{row.message}</p>
                      ) : null}
                      {checkResults[row.id] ? (
                        <p className="muted small" role="status">
                          {checkResults[row.id]}
                        </p>
                      ) : null}
                    </td>
                    <td className="actions" data-label="Actions">
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        disabled={!row.ok || checking === row.id}
                        onClick={() => void check(row)}
                      >
                        {checking === row.id ? 'Checking…' : 'Check this backup'}
                      </button>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : null}
      </div>
    </section>
  )
}

/** Strata: the second engine for very large models. TownCompute attaches to a
 * Strata server staff start themselves; it never installs or starts one. */
function StrataSection() {
  const load = useCallback(() => api.strataSettings(), [])
  const { data, error, loading, reload } = useApiData(load)

  if (!data) {
    return (
      <section className="card stack" aria-labelledby="strata-heading">
        <h2 id="strata-heading">AI engines</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }
  return <StrataBody initial={data} reload={reload} />
}

function StrataBody({
  initial,
  reload,
}: {
  initial: StrataSettings
  reload: () => void
}) {
  const [enabled, setEnabled] = useState(initial.enabled)
  const [baseUrl, setBaseUrl] = useState(initial.base_url)
  const [apiKey, setApiKey] = useState('')
  const [clearKey, setClearKey] = useState(false)
  const [budget, setBudget] = useState(String(initial.reasoning_budget_tokens))
  const [stall, setStall] = useState(String(initial.stall_timeout_seconds))
  const [queue, setQueue] = useState(String(initial.queue_limit))
  const [status, setStatus] = useState(initial.status)
  const [busy, setBusy] = useState(false)
  const [checking, setChecking] = useState(false)
  const [formError, setFormError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)

  const budgetNumber = Number.parseInt(budget, 10)
  const stallNumber = Number.parseInt(stall, 10)
  const queueNumber = Number.parseInt(queue, 10)
  const valid = strataFormValid({
    base_url: baseUrl,
    reasoning_budget_tokens: budgetNumber,
    stall_timeout_seconds: stallNumber,
    queue_limit: queueNumber,
  })

  async function save(event: FormEvent) {
    event.preventDefault()
    if (busy || !valid) return
    setBusy(true)
    setFormError(null)
    setNote(null)
    try {
      const saved = await api.saveStrataSettings({
        enabled,
        base_url: baseUrl.trim(),
        api_key: apiKey || undefined,
        clear_key: clearKey,
        reasoning_budget_tokens: budgetNumber,
        stall_timeout_seconds: stallNumber,
        queue_limit: queueNumber,
      })
      setStatus(saved.status)
      setApiKey('')
      setClearKey(false)
      setNote('Strata settings saved.')
      reload()
    } catch (cause) {
      setFormError(
        cause instanceof Error
          ? cause.message
          : 'The Strata settings could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  async function check() {
    if (checking) return
    setChecking(true)
    setNote(null)
    try {
      setStatus(await api.checkStrata())
    } catch (cause) {
      setStatus({
        running: false,
        model: null,
        models: [],
        error: cause instanceof Error ? cause.message : 'Strata could not be reached',
      })
    } finally {
      setChecking(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="strata-heading" data-testid="strata-settings">
      <div>
        <h2 id="strata-heading">AI engines</h2>
        <p className="muted small">
          LUCID answers chats on your own computers. Strata is a second engine
          for very large models: it keeps the most-used parts on the graphics
          card, others in memory and the rest on disk. Start Strata yourself on
          the computer that has the big model; TownCompute connects to it and
          never installs or starts it.
        </p>
        <p className="small" data-testid="strata-status">
          {status.running ? (
            <>
              <Pill tone="ready">Running</Pill>{' '}
              {status.model ? <span className="mono">{status.model}</span> : null}
            </>
          ) : (
            <>
              <Pill tone="off">Not running</Pill>{' '}
              <span className="muted">
                Start Strata on this computer, then press Check again.
              </span>
            </>
          )}
        </p>
        {status.error ? <p className="muted small">{status.error}</p> : null}
      </div>

      <form className="stack" id="strata-form" onSubmit={(event) => void save(event)}>
        <label className="check-row">
          <input
            type="checkbox"
            checked={enabled}
            onChange={(event) => setEnabled(event.target.checked)}
            data-testid="strata-enabled"
          />
          <span>Use Strata for big models</span>
        </label>
        <div className="field">
          <label htmlFor="strata-address">Strata address</label>
          <input
            id="strata-address"
            type="text"
            autoComplete="off"
            value={baseUrl}
            onChange={(event) => setBaseUrl(event.target.value)}
            placeholder="http://127.0.0.1:18191"
            data-testid="strata-address"
          />
          <span className="field-help">
            This computer (127.0.0.1 or localhost) or a private address on your
            local network.
          </span>
        </div>
        <div className="field">
          <label htmlFor="strata-key">API key (optional)</label>
          <input
            id="strata-key"
            type="password"
            autoComplete="new-password"
            value={apiKey}
            onChange={(event) => setApiKey(event.target.value)}
            placeholder={initial.key_set ? 'Saved — leave blank to keep it' : 'Optional'}
            data-testid="strata-key"
          />
          {initial.key_set ? (
            <span className="field-help">
              A key is saved{initial.key_last4 ? ` (ending ${initial.key_last4})` : ''}.
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={clearKey}
                  onChange={(event) => setClearKey(event.target.checked)}
                />
                <span>Remove the saved key</span>
              </label>
            </span>
          ) : null}
        </div>
        <div className="field">
          <label htmlFor="strata-budget">Thinking budget (tokens)</label>
          <input
            id="strata-budget"
            type="number"
            inputMode="numeric"
            min="0"
            max="16384"
            value={budget}
            onChange={(event) => setBudget(event.target.value)}
            data-testid="strata-budget"
          />
          <span className="field-help">
            Big models think before they answer. This leaves room for that
            thinking, and the answer gets extra room on top.
          </span>
        </div>
        <div className="field">
          <label htmlFor="strata-stall">Stall timeout (seconds)</label>
          <input
            id="strata-stall"
            type="number"
            inputMode="numeric"
            min="5"
            max="900"
            value={stall}
            onChange={(event) => setStall(event.target.value)}
            data-testid="strata-stall"
          />
          <span className="field-help">
            If Strata sends no new token for this long, the chat is answered by
            the next computer instead.
          </span>
        </div>
        <div className="field">
          <label htmlFor="strata-queue">Chats that may wait for a free slot</label>
          <input
            id="strata-queue"
            type="number"
            inputMode="numeric"
            min="0"
            max="32"
            value={queue}
            onChange={(event) => setQueue(event.target.value)}
            data-testid="strata-queue"
          />
          <span className="field-help">
            Strata answers one chat at a time. More chats than this fall back to
            another computer.
          </span>
        </div>
        {formError ? <p className="form-error" role="alert">{formError}</p> : null}
        {note ? (
          <p className="small" role="status">
            {note}
          </p>
        ) : null}
        <div className="btn-row">
          <button type="submit" className="btn btn-primary" disabled={busy || !valid}>
            {busy ? 'Saving…' : 'Save Strata settings'}
          </button>
          <button
            type="button"
            className="btn btn-secondary"
            disabled={checking}
            onClick={() => void check()}
            data-testid="strata-check"
          >
            {checking ? 'Checking…' : 'Check again'}
          </button>
        </div>
      </form>
    </section>
  )
}

type HttpsMode = 'acme' | 'cert' | 'self_signed' | 'none'

/** HTTPS: the three ways to secure the address, with Automatic certificates
 * as the third choice. The Automatic form saves its own settings. */
function HttpsSection() {
  const [mode, setMode] = useState<HttpsMode>('none')
  const [certPath, setCertPath] = useState('')
  const [keyPath, setKeyPath] = useState('')
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  const [formError, setFormError] = useState<string | null>(null)
  const [confirmOff, setConfirmOff] = useState(false)
  const [savedOff, setSavedOff] = useState(false)
  // No choice before the saved one is shown: it would replace the person's.
  const [loaded, setLoaded] = useState(false)

  useEffect(() => {
    let live = true
    api
      .setupWizard()
      .then((value) => {
        if (!live) return
        setMode(value.tls_mode === 'acme' ? 'acme' : (value.tls_mode ?? 'none'))
        setSavedOff((value.tls_mode ?? 'none') === 'none')
        setCertPath(value.tls_cert_path ?? '')
        setKeyPath(value.tls_key_path ?? '')
      })
      .catch(() => {
        if (live) setFormError('The saved HTTPS setting could not be read.')
      })
      .finally(() => {
        if (live) setLoaded(true)
      })
    return () => {
      live = false
    }
  }, [])

  async function save(choice: 'cert' | 'self_signed' | 'none') {
    if (busy) return
    setBusy(true)
    setFormError(null)
    setNote(null)
    try {
      const saved = await api.saveTls(
        choice === 'cert'
          ? { mode: 'cert', cert_path: certPath.trim(), key_path: keyPath.trim() }
          : { mode: choice },
      )
      setSavedOff(choice === 'none')
      setNote(saved.restart_required ? `${saved.message} ${RESTART_HOW}` : saved.message)
    } catch (cause) {
      setFormError(
        cause instanceof Error ? cause.message : 'The setting could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="https-heading">
      <h2 id="https-heading">HTTPS</h2>
      <p className="muted small">
        HTTPS keeps what members type private on the way to this computer. A
        certificate is a file that lets browsers trust it.
      </p>
      <fieldset className="field" disabled={!loaded}>
        <legend>How should members reach TownCompute?</legend>
        <label className="choice choice-block">
          <span className="choice-line">
            <input
              type="radio"
              name="settings-tls"
              value="self_signed"
              checked={mode === 'self_signed'}
              onChange={() => setMode('self_signed')}
            />
            Make a test certificate
          </span>
          <span className="choice-note">
            Works now; browsers show a warning the first time.
          </span>
        </label>
        <label className="choice choice-block">
          <span className="choice-line">
            <input
              type="radio"
              name="settings-tls"
              value="cert"
              checked={mode === 'cert'}
              onChange={() => setMode('cert')}
            />
            I already have a certificate
          </span>
          <span className="choice-note">
            For an organization with its own certificate files.
          </span>
        </label>
        <label className="choice choice-block">
          <span className="choice-line">
            <input
              type="radio"
              name="settings-tls"
              value="acme"
              checked={mode === 'acme'}
              onChange={() => setMode('acme')}
            />
            Automatic certificate (Let&apos;s Encrypt)
          </span>
          <span className="choice-note">
            TownCompute gets and renews a trusted certificate for a public
            address.
          </span>
        </label>
        <label className="choice choice-block">
          <span className="choice-line">
            <input
              type="radio"
              name="settings-tls"
              value="none"
              checked={mode === 'none'}
              onChange={() => setMode('none')}
            />
            Not now
          </span>
          <span className="choice-note">
            Members can connect, but without encryption.
          </span>
        </label>
      </fieldset>

      {mode === 'none' ? <p className="notice notice-warn">{NO_HTTPS_WARNING}</p> : null}

      {mode === 'acme' ? (
        <AutomaticHttpsForm onSaved={() => setSavedOff(false)} />
      ) : null}

      {mode === 'cert' ? (
        <div className="stack">
          <div className="field">
            <label htmlFor="settings-cert">Certificate file (.pem)</label>
            <input
              id="settings-cert"
              type="text"
              autoComplete="off"
              value={certPath}
              onChange={(event) => setCertPath(event.target.value)}
            />
          </div>
          <div className="field">
            <label htmlFor="settings-key">Private key file (.pem)</label>
            <input
              id="settings-key"
              type="text"
              autoComplete="off"
              value={keyPath}
              onChange={(event) => setKeyPath(event.target.value)}
            />
          </div>
          <div className="btn-row settings-https-actions">
            <button
              type="button"
              className="btn btn-primary"
              disabled={busy || !certPath.trim() || !keyPath.trim()}
              onClick={() => void save('cert')}
            >
              {busy ? 'Saving…' : 'Save certificate'}
            </button>
          </div>
        </div>
      ) : null}

      {mode === 'self_signed' ? (
        <div className="btn-row settings-https-actions">
          <button
            type="button"
            className="btn btn-secondary"
            disabled={busy}
            onClick={() => void save('self_signed')}
          >
            Make a test certificate
          </button>
        </div>
      ) : null}

      {mode === 'none' ? (
        <div className="btn-row settings-https-actions">
          <button
            type="button"
            className="btn btn-secondary"
            disabled={busy || !loaded || savedOff}
            onClick={() => setConfirmOff(true)}
          >
            Turn HTTPS off
          </button>
        </div>
      ) : null}

      {formError ? <p className="form-error" role="alert">{formError}</p> : null}
      {note ? (
        <p className="small" role="status">
          {note}
        </p>
      ) : null}

      {confirmOff ? (
        <Modal
          title="Turn HTTPS off?"
          onClose={() => setConfirmOff(false)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirmOff(false)}
              >
                Keep HTTPS on
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => {
                  setConfirmOff(false)
                  void save('none')
                }}
              >
                {busy ? 'Turning off…' : 'Turn HTTPS off'}
              </button>
            </>
          }
        >
          <p>
            Without HTTPS, everyone on the same network can read what members
            type and the answers they get. Only turn it off on a computer that
            never joins another network.
          </p>
        </Modal>
      ) : null}
    </section>
  )
}

/** One organization-wide switch: every staff member must use two-step sign-in. */
function StaffSecuritySection() {
  const { refresh } = useAuth()
  const load = useCallback(() => api.orgSettings(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [busy, setBusy] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  const [formError, setFormError] = useState<string | null>(null)

  if (!data) {
    return (
      <section className="card stack" aria-labelledby="staff-security-heading">
        <h2 id="staff-security-heading">Sign-in security</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }

  async function toggle(required: boolean) {
    if (busy || !data) return
    setBusy(true)
    setFormError(null)
    setNote(null)
    try {
      await api.saveOrgSettings({
        monthly_allowance_cents: data.monthly_allowance_cents,
        mode: data.mode,
        reminder_at_pct: data.reminder_at_pct,
        grace_days: data.grace_days,
        local_only: data.local_only,
        require_two_step: required,
      })
      setNote(
        required
          ? 'Saved. Every staff member must turn on two-step sign-in at their next sign-in.'
          : 'Saved. Two-step sign-in is now optional for staff.',
      )
      reload()
      // An admin without two-step goes to the screen that turns it on at once.
      await refresh()
    } catch (cause) {
      setFormError(
        cause instanceof Error ? cause.message : 'The setting could not be saved',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="card stack" aria-labelledby="staff-security-heading">
      <h2 id="staff-security-heading">Sign-in security</h2>
      <p className="muted small">
        Two-step sign-in asks staff for a code from their phone as well as their
        password. Each staff member turns it on from &quot;Sign-in security&quot; in the menu.
      </p>
      <label className="check-row">
        <input
          type="checkbox"
          checked={data.require_two_step}
          disabled={busy}
          onChange={(event) => void toggle(event.target.checked)}
        />
        Require two-step sign-in for all staff
      </label>
      {formError ? <p className="form-error" role="alert">{formError}</p> : null}
      {note ? (
        <p className="small" role="status">
          {note}
        </p>
      ) : null}
    </section>
  )
}

export function Settings() {
  const load = useCallback(() => api.emailSettings(), [])
  const { data, error, loading } = useApiData(load)

  return (
    <section className="stack">
      <PageHead
        title="Settings"
        intro="Organization-wide settings that staff look after."
      />
      <section className="card stack" aria-labelledby="setup-link-heading">
        <h2 id="setup-link-heading">Setup</h2>
        <p className="muted small">
          Change the address, HTTPS, the AI model or the test chat by opening the
          setup wizard again.
        </p>
        <div className="btn-row">
          <Link className="btn btn-secondary" to="/setup">
            Open the setup wizard again
          </Link>
        </div>
      </section>
      {error ? <p className="error-text" role="alert">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      <HttpsSection />
      <StrataSection />
      <StaffSecuritySection />
      <AgentAccessSection />
      {data ? <EmailSection initial={data} /> : null}
      <NoticeLoader />
      <RecordsSection />
      <BackupsSection />
      <UpdatesSection />
      <SupportSection />
    </section>
  )
}
