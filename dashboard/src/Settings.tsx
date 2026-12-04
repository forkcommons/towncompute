import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { Link } from 'react-router-dom'
import { api } from './api'
import { PageHead } from './ui'
import { useApiData } from './useApiData'
import type { EmailSettings } from './types'

type Security = EmailSettings['security']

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
            <option value="starttls">STARTTLS</option>
            <option value="tls">TLS</option>
            <option value="none">None</option>
          </select>
        </div>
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
        {error ? <p className="form-error">{error}</p> : null}
        {note ? <p className="muted small">{note}</p> : null}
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
        {testResult ? <p className="muted small">{testResult}</p> : null}
      </form>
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
      {error ? <p className="error-text">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      {data ? <EmailSection initial={data} /> : null}
    </section>
  )
}
