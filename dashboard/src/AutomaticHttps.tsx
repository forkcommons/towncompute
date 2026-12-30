import { useCallback, useEffect, useState } from 'react'
import { api } from './api'
import { RESTART_HOW } from './restart'
import { when } from './format'
import { zoneFromDomain } from './setupSteps'
import type { AcmeSettings, AcmeStatus } from './types'

function message(cause: unknown): string {
  return cause instanceof Error ? cause.message : 'Something went wrong.'
}

/** Plain words for the last try on the status line. */
function lastResult(status: AcmeStatus | null): string {
  if (!status?.enabled) return 'Automatic certificates are not turned on yet.'
  if (!status.last_attempt_at) return 'No try yet.'
  if (status.last_error) return `It failed: ${status.last_error}`
  if (status.cert_present) return 'It worked.'
  return 'No result yet.'
}

/**
 * The Automatic certificate (Let's Encrypt) form, shared by the setup wizard's
 * HTTPS step and Settings. The Hostinger token is write-only: the field is
 * empty after a save and the service only ever reports `dns_token_set`.
 */
export function AutomaticHttpsForm({
  initialDomain = '',
  onSaved,
}: {
  initialDomain?: string
  onSaved?: (settings: AcmeSettings) => void
}) {
  const [domain, setDomain] = useState(initialDomain)
  const [email, setEmail] = useState('')
  const [challenge, setChallenge] = useState<'http-01' | 'dns-01'>('dns-01')
  const [staging, setStaging] = useState(true)
  const [zone, setZone] = useState(zoneFromDomain(initialDomain))
  const [zoneTouched, setZoneTouched] = useState(false)
  const [token, setToken] = useState('')
  const [tokenSaved, setTokenSaved] = useState(false)
  const [status, setStatus] = useState<AcmeStatus | null>(null)
  const [saved, setSaved] = useState(false)
  const [note, setNote] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState<'save' | 'issue' | null>(null)
  // Nothing may be typed before the saved values are in: they would overwrite it.
  const [loaded, setLoaded] = useState(false)

  const loadStatus = useCallback(async () => {
    try {
      setStatus(await api.acmeStatus())
    } catch {
      setStatus(null)
    }
  }, [])

  useEffect(() => {
    let live = true
    api
      .acmeSettings()
      .then((value) => {
        if (!live) return
        // Until Automatic has been saved once, the columns still hold the old
        // schema defaults. Show the defaults the choice means: DNS at
        // Hostinger and the test server on.
        const configured = Boolean(value.domain)
        setDomain(value.domain ?? initialDomain)
        setEmail(value.email ?? '')
        setChallenge(configured ? value.challenge : 'dns-01')
        setStaging(configured ? value.staging : true)
        setZone(value.dns_zone ?? zoneFromDomain(value.domain ?? initialDomain))
        setTokenSaved(value.dns_token_set)
        setSaved(Boolean(value.domain))
      })
      .catch(() => {
        // The form still works; a save will report the problem.
      })
      .finally(() => {
        if (live) setLoaded(true)
      })
    // Loading the saved status is an external read that lands in state.
    // oxlint-disable-next-line react/set-state-in-effect
    void loadStatus()
    return () => {
      live = false
    }
  }, [initialDomain, loadStatus])

  function changeDomain(value: string) {
    setDomain(value)
    if (!zoneTouched) setZone(zoneFromDomain(value))
  }

  async function save() {
    if (busy) return
    setBusy('save')
    setError(null)
    setNote(null)
    try {
      const value = await api.saveAcmeSettings({
        domain: domain.trim(),
        email: email.trim(),
        challenge,
        staging,
        dns_provider: challenge === 'dns-01' ? 'hostinger' : null,
        dns_zone: zone.trim(),
        dns_token: token.trim() ? token.trim() : null,
      })
      setToken('')
      setTokenSaved(value.dns_token_set)
      setSaved(true)
      setNote(`Saved. A restart is needed. ${RESTART_HOW}`)
      onSaved?.(value)
      await loadStatus()
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(null)
    }
  }

  async function issue() {
    if (busy) return
    setBusy('issue')
    setError(null)
    setNote('Getting a certificate. This can take a minute…')
    try {
      const result = await api.issueCertificate()
      setNote(`Certificate ready. It is valid until ${when(result.expires_at)}.`)
      await loadStatus()
    } catch (cause) {
      setNote(null)
      setError(`TownCompute could not get a certificate yet. ${message(cause)}`)
    } finally {
      setBusy(null)
    }
  }

  return (
    <fieldset className="stack acme-form bare" disabled={!loaded}>
      <div className="field">
        <label htmlFor="acme-domain">Web address</label>
        <input
          id="acme-domain"
          type="text"
          autoComplete="off"
          placeholder="hub.example.org"
          value={domain}
          onChange={(event) => changeDomain(event.target.value)}
          data-testid="acme-domain"
        />
        <span className="field-help">
          The address people type to reach TownCompute. It must point to this
          computer.
        </span>
      </div>
      <div className="field">
        <label htmlFor="acme-email">Contact email</label>
        <input
          id="acme-email"
          type="email"
          autoComplete="email"
          value={email}
          onChange={(event) => setEmail(event.target.value)}
          data-testid="acme-email"
        />
        <span className="field-help">
          Let&apos;s Encrypt uses this to warn you if a certificate needs
          attention.
        </span>
      </div>
      <div className="field">
        <label htmlFor="acme-challenge">How to prove the address is yours</label>
        <select
          id="acme-challenge"
          value={challenge}
          onChange={(event) =>
            setChallenge(event.target.value === 'http-01' ? 'http-01' : 'dns-01')
          }
          data-testid="acme-challenge"
        >
          <option value="dns-01">DNS record at Hostinger</option>
          <option value="http-01">Open port 80</option>
        </select>
        <span className="field-help">
          {challenge === 'dns-01'
            ? 'TownCompute adds a DNS record for you. Choose this when the domain uses Hostinger and the computer has no open port.'
            : 'TownCompute answers the check on port 80. Your network must allow port 80 from the internet.'}
        </span>
      </div>
      {challenge === 'dns-01' ? (
        <>
          <div className="field">
            <label htmlFor="acme-token">Hostinger API token</label>
            <input
              id="acme-token"
              type="password"
              autoComplete="new-password"
              placeholder={tokenSaved ? 'Saved. Leave empty to keep it.' : ''}
              value={token}
              onChange={(event) => setToken(event.target.value)}
              data-testid="acme-token"
            />
            <span className="field-help">
              This token can change everything in your Hostinger account. Give
              it an expiry date, keep it secret, and delete it in Hostinger when
              you stop using automatic certificates.
            </span>
            {tokenSaved ? (
              <span className="small" role="status" data-testid="acme-token-saved">
                Saved
              </span>
            ) : null}
          </div>
          <div className="field">
            <label htmlFor="acme-zone">DNS zone</label>
            <input
              id="acme-zone"
              type="text"
              autoComplete="off"
              value={zone}
              onChange={(event) => {
                setZoneTouched(true)
                setZone(event.target.value)
              }}
              data-testid="acme-zone"
            />
            <span className="field-help">
              The domain name you manage in Hostinger, usually without the first
              part.
            </span>
          </div>
        </>
      ) : null}
      <label className="check-row">
        <input
          type="checkbox"
          checked={staging}
          onChange={(event) => setStaging(event.target.checked)}
          data-testid="acme-staging"
        />
        Use the Let&apos;s Encrypt test server
      </label>
      <p className="muted small">
        Test certificates are not trusted by browsers, but nothing counts
        against the real limits. Turn this off when the test works.
      </p>
      {error ? (
        <p className="form-error" role="alert" data-testid="acme-error">
          {error}
        </p>
      ) : null}
      {note ? (
        <p className="small" role="status" data-testid="acme-note">
          {note}
        </p>
      ) : null}
      <div className="btn-row acme-actions">
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy !== null || !domain.trim()}
          onClick={() => void save()}
          data-testid="acme-save"
        >
          {busy === 'save' ? 'Saving…' : 'Save'}
        </button>
        <button
          type="button"
          className="btn btn-secondary"
          disabled={busy !== null || !saved}
          onClick={() => void issue()}
          data-testid="acme-issue"
        >
          {busy === 'issue' ? 'Getting a certificate…' : 'Get certificate now'}
        </button>
      </div>
      <div className="muted small" data-testid="acme-status">
        <p>
          Last try: {when(status?.last_attempt_at ?? null)}. {lastResult(status)}
        </p>
        <p>
          {status?.cert_expires_at
            ? `Valid until ${new Date(status.cert_expires_at).toLocaleDateString()}.`
            : 'No certificate saved yet.'}
        </p>
      </div>
    </fieldset>
  )
}
