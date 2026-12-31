import { useCallback, useEffect, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { copyText } from './clipboard'
import { when } from './format'
import {
  AGENT_DEFAULT_RATE_LIMIT_RPM,
  AGENT_DEFAULT_TTL_SECONDS,
  AGENT_MAX_LABEL_LENGTH,
  AGENT_MAX_RATE_LIMIT_RPM,
  AGENT_MAX_TTL_SECONDS,
  AGENT_MIN_RATE_LIMIT_RPM,
  AGENT_MIN_TTL_SECONDS,
  AGENT_SCOPE_OPTIONS,
  tokenStatus,
  totalRejectedCount,
  validateMintForm,
} from './agentAccessHelpers'
import { Pill } from './ui'
import type {
  AgentAccessSnapshot,
  AgentPolicy,
  AgentTokenMintResponse,
} from './types'

/** Operator controls for ForkCommons Agent-Ready Standard v1.0. */
export function AgentAccessSection() {
  const [data, setData] = useState<AgentAccessSnapshot | null>(null)
  const [loading, setLoading] = useState(true)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [refreshError, setRefreshError] = useState<string | null>(null)
  const [savingPolicy, setSavingPolicy] = useState(false)
  const [policyError, setPolicyError] = useState<string | null>(null)
  const [policyNote, setPolicyNote] = useState<string | null>(null)

  const [label, setLabel] = useState('')
  const [scopes, setScopes] = useState<string[]>(['read:health'])
  const [ttlSeconds, setTtlSeconds] = useState(String(AGENT_DEFAULT_TTL_SECONDS))
  const [rateLimitRpm, setRateLimitRpm] = useState(
    String(AGENT_DEFAULT_RATE_LIMIT_RPM),
  )
  const [minting, setMinting] = useState(false)
  const [mintError, setMintError] = useState<string | null>(null)
  // Kept separate from snapshot reloads so a transient refresh error never hides a one-time token.
  const [minted, setMinted] = useState<AgentTokenMintResponse | null>(null)
  const [copied, setCopied] = useState<'idle' | 'ok' | 'failed'>('idle')
  const [revokingId, setRevokingId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  const loadSnapshot = useCallback(async (background: boolean) => {
    try {
      const next = await api.agentAccess()
      setData(next)
      setLoadError(null)
      setRefreshError(null)
    } catch (cause) {
      const msg =
        cause instanceof Error
          ? cause.message
          : 'Could not load agent access settings.'
      if (background) {
        setRefreshError(msg)
      } else {
        setLoadError(msg)
      }
    } finally {
      setLoading(false)
    }
  }, [])

  useEffect(() => {
    let active = true
    void api
      .agentAccess()
      .then((next) => {
        if (!active) return
        setData(next)
        setLoadError(null)
        setRefreshError(null)
      })
      .catch((cause) => {
        if (!active) return
        setLoadError(
          cause instanceof Error
            ? cause.message
            : 'Could not load agent access settings.',
        )
      })
      .finally(() => {
        if (active) setLoading(false)
      })
    return () => {
      active = false
    }
  }, [])

  async function updatePolicy(patch: Partial<AgentPolicy>) {
    if (!data || savingPolicy) return
    const next: AgentPolicy = { ...data.policy, ...patch }
    setSavingPolicy(true)
    setPolicyError(null)
    setPolicyNote(null)
    try {
      const saved = await api.saveAgentPolicy(next)
      setData((prev) => (prev ? { ...prev, policy: saved, corrupt_state: false } : prev))
      setPolicyNote('Saved agent access policy.')
      void loadSnapshot(true)
    } catch (cause) {
      setPolicyError(
        cause instanceof Error
          ? cause.message
          : 'Could not save agent access policy.',
      )
    } finally {
      setSavingPolicy(false)
    }
  }

  function toggleScope(scope: string) {
    setScopes((prev) =>
      prev.includes(scope) ? prev.filter((item) => item !== scope) : [...prev, scope],
    )
  }

  async function handleMint(event: FormEvent) {
    event.preventDefault()
    if (minting) return
    const checked = validateMintForm({ label, scopes, ttlSeconds, rateLimitRpm })
    if (checked.error) {
      setMintError(checked.error)
      return
    }
    setMinting(true)
    setMintError(null)
    setActionError(null)
    setCopied('idle')
    try {
      const created = await api.mintAgentToken({
        label: label.trim(),
        scopes,
        ttl_seconds: checked.ttl,
        rate_limit_rpm: checked.rpm,
      })
      setMinted(created)
      setLabel('')
      setData((prev) =>
        prev
          ? {
              ...prev,
              tokens: [created.record, ...prev.tokens],
              corrupt_state: false,
            }
          : prev,
      )
      void loadSnapshot(true)
    } catch (cause) {
      setMintError(
        cause instanceof Error ? cause.message : 'Could not create agent token.',
      )
    } finally {
      setMinting(false)
    }
  }

  async function handleRevoke(id: string) {
    if (revokingId) return
    setRevokingId(id)
    setActionError(null)
    try {
      const updated = await api.revokeAgentToken(id)
      setData((prev) =>
        prev
          ? {
              ...prev,
              tokens: prev.tokens.map((tok) => (tok.id === id ? updated : tok)),
            }
          : prev,
      )
      void loadSnapshot(true)
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : 'Could not revoke agent token.',
      )
    } finally {
      setRevokingId(null)
    }
  }

  async function handleCopyToken() {
    if (!minted) return
    const ok = await copyText(minted.token)
    setCopied(ok ? 'ok' : 'failed')
  }

  const rejectedTotal = data ? totalRejectedCount(data.rejected_summary) : 0

  return (
    <section className="card stack" aria-labelledby="agent-access-heading">
      <div
        style={{
          display: 'flex',
          justifyContent: 'space-between',
          alignItems: 'flex-start',
          gap: '1rem',
          flexWrap: 'wrap',
        }}
      >
        <div>
          <h2 id="agent-access-heading">Agent access</h2>
          <p className="muted small">
            Control how AI agents discover public information and whether
            scoped, revocable agent tokens may call the read-only MCP endpoint
            (<span className="mono">/agent/mcp</span>). Agent tokens can never
            reach staff, member, sign-in, or setup screens.
          </p>
        </div>
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={loading}
          onClick={() => {
            if (!data && !minted) setLoading(true)
            void loadSnapshot(Boolean(data || minted))
          }}
        >
          Refresh
        </button>
      </div>

      {data?.corrupt_state ? (
        <p className="form-error" role="alert">
          The saved <span className="mono">agent-access.json</span> file was
          corrupt or invalid, so TownCompute switched all agent access off to
          fail safe and attempts to back up the original file before allowing a
          clean save. Saving is refused if the backup cannot be written.
        </p>
      ) : null}

      {loadError && !data && !minted ? (
        <p className="error-text" role="alert">
          {loadError}
        </p>
      ) : null}

      {refreshError ? (
        <p className="form-error" role="alert">
          Could not refresh the list right now: {refreshError}. Any newly
          created token below remains visible.
        </p>
      ) : null}

      {minted ? (
        <div
          className="card stack"
          style={{
            background: 'var(--tone-ready-bg)',
            borderColor: 'var(--tone-ready-text)',
          }}
        >
          <p role="status" aria-live="polite">
            <strong>
              New agent token created — copy it now; it is shown only once.
            </strong>
          </p>
          <p className="small">
            Label: <strong>{minted.record.label}</strong> · Expires{' '}
            {when(minted.record.expires_at)}
          </p>
          <code
            className="mono"
            style={{ wordBreak: 'break-all', display: 'block' }}
          >
            {minted.token}
          </code>
          {copied === 'failed' ? (
            <p className="form-error" role="alert">
              Could not copy automatically. Select and copy the token above.
            </p>
          ) : null}
          <div className="btn-row">
            <button
              type="button"
              className="btn btn-primary btn-sm"
              onClick={() => void handleCopyToken()}
            >
              {copied === 'ok' ? 'Copied' : 'Copy token'}
            </button>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => {
                setMinted(null)
                setCopied('idle')
              }}
            >
              Dismiss
            </button>
          </div>
        </div>
      ) : null}

      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <>
          <div className="stack">
            <h3>Access policy</h3>
            <label
              className="switch-row"
              style={{ minHeight: '44px', alignItems: 'center' }}
            >
              <input
                type="checkbox"
                checked={data.policy.public_agents}
                disabled={savingPolicy}
                onChange={(e) =>
                  void updatePolicy({ public_agents: e.target.checked })
                }
              />
              <span className="switch-text">
                <strong>Allow public AI agents</strong>
                <span>
                  Serves <span className="mono">/llms.txt</span>,{' '}
                  <span className="mono">/api/public/info</span>,{' '}
                  <span className="mono">/api/public/openapi.json</span>, and
                  allows public discovery paths in{' '}
                  <span className="mono">/robots.txt</span>.
                </span>
              </span>
            </label>

            <label
              className="switch-row"
              style={{ minHeight: '44px', alignItems: 'center' }}
            >
              <input
                type="checkbox"
                checked={data.policy.ai_training}
                disabled={savingPolicy}
                onChange={(e) =>
                  void updatePolicy({ ai_training: e.target.checked })
                }
              />
              <span className="switch-text">
                <strong>Allow AI model training crawlers</strong>
                <span>
                  Off by default (<span className="mono">ai-train=no</span>).
                  Updates <span className="mono">Content-Signal</span> and
                  training-bot rules in{' '}
                  <span className="mono">/robots.txt</span>.
                </span>
              </span>
            </label>

            <label
              className="switch-row"
              style={{ minHeight: '44px', alignItems: 'center' }}
            >
              <input
                type="checkbox"
                checked={data.policy.delegated_agents}
                disabled={savingPolicy}
                onChange={(e) =>
                  void updatePolicy({ delegated_agents: e.target.checked })
                }
              />
              <span className="switch-text">
                <strong>Allow delegated agent tokens (MCP)</strong>
                <span>
                  Off by default. Enables{' '}
                  <span className="mono">POST /agent/mcp</span> for valid,
                  non-revoked <span className="mono">tc_agent_</span> Bearer
                  tokens below.
                </span>
              </span>
            </label>

            {policyError ? (
              <p className="form-error" role="alert">
                {policyError}
              </p>
            ) : null}
            {policyNote ? (
              <p className="small" role="status">
                {policyNote}
              </p>
            ) : null}
          </div>

          <hr />

          <form className="stack" noValidate onSubmit={(e) => void handleMint(e)}>
            <h3>Create a delegated agent token</h3>
            <div className="settings-grid">
              <div className="field">
                <label htmlFor="agent-token-label">Token label</label>
                <input
                  id="agent-token-label"
                  type="text"
                  maxLength={AGENT_MAX_LABEL_LENGTH}
                  aria-describedby="agent-token-label-help"
                  aria-invalid={Boolean(mintError && /label/i.test(mintError))}
                  value={label}
                  onChange={(e) => setLabel(e.target.value)}
                  placeholder="e.g. Ops monitoring agent"
                />
                <span id="agent-token-label-help" className="field-help">
                  Up to {AGENT_MAX_LABEL_LENGTH} characters.
                </span>
              </div>
              <div className="field">
                <label htmlFor="agent-token-ttl">Lifetime (seconds)</label>
                <input
                  id="agent-token-ttl"
                  type="number"
                  min={AGENT_MIN_TTL_SECONDS}
                  max={AGENT_MAX_TTL_SECONDS}
                  step={1}
                  aria-describedby="agent-token-ttl-help"
                  aria-invalid={Boolean(
                    mintError && /lifetime/i.test(mintError),
                  )}
                  value={ttlSeconds}
                  onChange={(e) => setTtlSeconds(e.target.value)}
                />
                <span id="agent-token-ttl-help" className="field-help">
                  {AGENT_MIN_TTL_SECONDS} to {AGENT_MAX_TTL_SECONDS} seconds
                  (default 30 days).
                </span>
              </div>
              <div className="field">
                <label htmlFor="agent-token-rpm">
                  Rate limit (requests / min)
                </label>
                <input
                  id="agent-token-rpm"
                  type="number"
                  min={AGENT_MIN_RATE_LIMIT_RPM}
                  max={AGENT_MAX_RATE_LIMIT_RPM}
                  step={1}
                  aria-describedby="agent-token-rpm-help"
                  aria-invalid={Boolean(
                    mintError && /rate limit/i.test(mintError),
                  )}
                  value={rateLimitRpm}
                  onChange={(e) => setRateLimitRpm(e.target.value)}
                />
                <span id="agent-token-rpm-help" className="field-help">
                  {AGENT_MIN_RATE_LIMIT_RPM} to {AGENT_MAX_RATE_LIMIT_RPM} per
                  minute.
                </span>
              </div>
            </div>

            <fieldset
              style={{ border: 0, padding: 0, margin: 0 }}
              className="stack"
            >
              <legend className="small">
                <strong>Permissions (scopes)</strong>
              </legend>
              {AGENT_SCOPE_OPTIONS.map((opt) => (
                <label
                  key={opt.id}
                  className="switch-row"
                  style={{ minHeight: '44px', alignItems: 'center' }}
                >
                  <input
                    type="checkbox"
                    checked={scopes.includes(opt.id)}
                    onChange={() => toggleScope(opt.id)}
                  />
                  <span className="switch-text">
                    <strong>{opt.label}</strong>
                    <span>{opt.help}</span>
                  </span>
                </label>
              ))}
            </fieldset>

            {mintError ? (
              <p className="form-error" role="alert">
                {mintError}
              </p>
            ) : null}

            <div className="btn-row">
              <button
                type="submit"
                className="btn btn-primary"
                disabled={minting}
              >
                {minting ? 'Creating…' : 'Create agent token'}
              </button>
            </div>
          </form>

          <hr />

          <div className="stack">
            <h3>Agent tokens</h3>
            {actionError ? (
              <p className="form-error" role="alert">
                {actionError}
              </p>
            ) : null}
            {data.tokens.length === 0 ? (
              <p className="muted small">No agent tokens created yet.</p>
            ) : (
              <div className="table-scroll">
                <table>
                  <thead>
                    <tr>
                      <th>Label</th>
                      <th>Prefix</th>
                      <th>Scopes</th>
                      <th>Limit</th>
                      <th>Expires</th>
                      <th>Status</th>
                      <th aria-label="Actions" />
                    </tr>
                  </thead>
                  <tbody>
                    {data.tokens.map((tok) => {
                      const status = tokenStatus(tok)
                      return (
                        <tr key={tok.id}>
                          <td>{tok.label}</td>
                          <td className="mono">{tok.prefix}</td>
                          <td className="mono">{tok.scopes.join(', ')}</td>
                          <td>{tok.rate_limit_rpm}/min</td>
                          <td>{when(tok.expires_at)}</td>
                          <td>
                            <Pill tone={status.tone}>{status.label}</Pill>
                          </td>
                          <td className="actions">
                            {tok.revoked_at ? null : (
                              <button
                                type="button"
                                className="btn btn-secondary btn-sm"
                                aria-label={`Revoke ${tok.label}`}
                                disabled={revokingId === tok.id}
                                onClick={() => void handleRevoke(tok.id)}
                              >
                                {revokingId === tok.id ? 'Revoking…' : 'Revoke'}
                              </button>
                            )}
                          </td>
                        </tr>
                      )
                    })}
                  </tbody>
                </table>
              </div>
            )}
          </div>

          <hr />

          <div className="stack">
            <h3>Recent agent activity</h3>
            <p className="muted small">
              Authenticated MCP calls are logged below (newest first, up to 500
              entries). Liveness pings ({data.ping_count}) and rejected probes (
              {rejectedTotal}) are counted in memory so floods cannot wipe
              audit history.
            </p>
            {data.audit.length === 0 ? (
              <p className="muted small">No authenticated agent calls yet.</p>
            ) : (
              <div className="table-scroll">
                <table>
                  <thead>
                    <tr>
                      <th>When</th>
                      <th>Token</th>
                      <th>Method</th>
                      <th>Tool</th>
                      <th>Outcome</th>
                    </tr>
                  </thead>
                  <tbody>
                    {data.audit.slice(0, 25).map((entry) => (
                      <tr key={entry.id}>
                        <td>{when(entry.timestamp)}</td>
                        <td>{entry.token_name}</td>
                        <td className="mono">{entry.method}</td>
                        <td className="mono">{entry.path_or_tool}</td>
                        <td>
                          <Pill
                            tone={entry.outcome === 'ok' ? 'ready' : 'danger'}
                          >
                            {entry.outcome} ({entry.status_code})
                          </Pill>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </>
      ) : null}
    </section>
  )
}
