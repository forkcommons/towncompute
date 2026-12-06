import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import { moneyWithCredits } from './format'
import { Drawer, Empty, LoadError, PageHead, Pill, type Tone } from './ui'
import { useApiData } from './useApiData'
import type { AllowanceRow, OrgSettings } from './types'

const STATE: Record<AllowanceRow['state'], { label: string; tone: Tone }> = {
  ok: { label: 'Within allowance', tone: 'ready' },
  reminded: { label: 'Reminder sent', tone: 'warn' },
  grace: { label: 'Grace period', tone: 'warn' },
  cutoff: { label: 'Cut off', tone: 'danger' },
}

/** "Dec 4 to Jan 3" instead of two ISO dates. */
function periodLabel(start: string, end: string): string {
  const fmt = (value: string) => {
    const parsed = new Date(`${value}T00:00:00`)
    return Number.isNaN(parsed.getTime())
      ? value
      : parsed.toLocaleDateString(undefined, { month: 'short', day: 'numeric' })
  }
  return `${fmt(start)} to ${fmt(end)}`
}

function TopupDrawer({
  row,
  onClose,
  onDone,
}: {
  row: AllowanceRow
  onClose: () => void
  onDone: () => void
}) {
  const [dollars, setDollars] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const amount = Number.parseFloat(dollars)
  const valid = Number.isFinite(amount) && amount > 0

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid) return
    setBusy(true)
    setError(null)
    try {
      await api.topup(row.account_id, Math.round(amount * 100))
      onDone()
      onClose()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not add credit')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title={`Add credit for ${row.email ?? row.display_name}`}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="topup-form"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Adding…' : 'Add credit'}
          </button>
        </>
      }
    >
      <form id="topup-form" className="stack" onSubmit={(event) => void submit(event)}>
        <div className="field">
          <label htmlFor="topup-amount">
            Amount in dollars<span className="required">*</span>
          </label>
          <input
            id="topup-amount"
            type="number"
            min="0.01"
            step="0.01"
            inputMode="decimal"
            value={dollars}
            onChange={(event) => setDollars(event.target.value)}
            aria-invalid={dollars !== '' && !valid ? 'true' : undefined}
          />
          <span className="field-help">
            This is added on top of the monthly allowance.
          </span>
          {dollars !== '' && !valid ? (
            <span className="field-error">Enter an amount above zero.</span>
          ) : null}
        </div>
        {error ? <p className="form-error" role="alert">{error}</p> : null}
      </form>
    </Drawer>
  )
}

function OrgSettingsCard({
  initial,
  admin,
  onSaved,
}: {
  initial: OrgSettings
  admin: boolean
  onSaved: () => void
}) {
  const [dollars, setDollars] = useState(
    (initial.monthly_allowance_cents / 100).toFixed(2),
  )
  const [mode, setMode] = useState<OrgSettings['mode']>(initial.mode)
  const [reminder, setReminder] = useState(String(initial.reminder_at_pct))
  const [grace, setGrace] = useState(String(initial.grace_days))
  const [localOnly, setLocalOnly] = useState(initial.local_only)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [saved, setSaved] = useState(false)

  const amount = Number.parseFloat(dollars)
  const pct = Number.parseInt(reminder, 10)
  const days = Number.parseInt(grace, 10)
  const valid =
    Number.isFinite(amount) &&
    amount >= 0 &&
    Number.isInteger(pct) &&
    pct >= 1 &&
    pct <= 100 &&
    Number.isInteger(days) &&
    days >= 0

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!admin || !valid || busy) return
    setBusy(true)
    setError(null)
    setSaved(false)
    try {
      await api.saveOrgSettings({
        monthly_allowance_cents: Math.round(amount * 100),
        mode,
        reminder_at_pct: pct,
        grace_days: days,
        local_only: localOnly,
        require_two_step: initial.require_two_step,
      })
      setSaved(true)
      onSaved()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not save settings')
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="table-card" data-testid="org-settings-card">
      <form className="stack settings-form" onSubmit={(event) => void submit(event)}>
        <div className="settings-head">
          <h2>Settings</h2>
          <p className="muted small">
            These rules apply to everyone in the organization. A person's
            monthly allowance resets on the day they joined.
          </p>
        </div>
        <div className="settings-grid">
          <div className="field">
            <label htmlFor="org-allowance-cents">
              Monthly allowance per person ($)
            </label>
            <input
              id="org-allowance-cents"
              type="number"
              min="0"
              step="0.01"
              inputMode="decimal"
              value={dollars}
              disabled={!admin}
              onChange={(event) => setDollars(event.target.value)}
            />
            <span className="field-help">
              Each person gets this much credit each month. 1 credit = 1 cent.
            </span>
          </div>
          <div className="field">
            <label htmlFor="org-allowance-mode">Mode</label>
            <select
              id="org-allowance-mode"
              value={mode}
              disabled={!admin}
              onChange={(event) =>
                setMode(event.target.value === 'enforce' ? 'enforce' : 'report_only')
              }
            >
              <option value="report_only">Only tell me</option>
              <option value="enforce">Stop at the limit</option>
            </select>
            <span className="field-help">
              Choose whether to only warn you, or stop chats at the limit.
            </span>
          </div>
          <div className="field">
            <label htmlFor="org-allowance-reminder">Remind at (% used)</label>
            <input
              id="org-allowance-reminder"
              type="number"
              min="1"
              max="100"
              step="1"
              value={reminder}
              disabled={!admin}
              onChange={(event) => setReminder(event.target.value)}
            />
            <span className="field-help">
              Send a reminder when this share of the allowance is used.
            </span>
          </div>
          <div className="field">
            <label htmlFor="org-allowance-grace">Grace period (days)</label>
            <input
              id="org-allowance-grace"
              type="number"
              min="0"
              step="1"
              value={grace}
              disabled={!admin}
              onChange={(event) => setGrace(event.target.value)}
            />
            <span className="field-help">
              Extra days of chat after the allowance runs out, before a stop.
            </span>
          </div>
        </div>
        <div className="switch-row">
          <input
            id="org-local-only"
            type="checkbox"
            role="switch"
            checked={localOnly}
            disabled={!admin || initial.local_only_forced}
            onChange={(event) => setLocalOnly(event.target.checked)}
          />
          <label className="switch-text" htmlFor="org-local-only">
            <strong>Local-only mode</strong>
            <span>
              Chats never leave this machine. Backup providers are turned off.
            </span>
          </label>
        </div>
        {initial.local_only_forced ? (
          <p className="muted small">
            Local-only mode is fixed on by the server configuration.
          </p>
        ) : null}
        <div className="btn-row">
          {admin ? (
            <button type="submit" className="btn btn-primary" disabled={busy || !valid}>
              {busy ? 'Saving…' : 'Save settings'}
            </button>
          ) : (
            <span className="muted small">
              Only an admin can change these settings.
            </span>
          )}
          {saved ? (
            <span className="muted small" data-testid="org-settings-status" role="status">
              Saved.
            </span>
          ) : null}
          {error ? <span className="form-error" role="alert">{error}</span> : null}
        </div>
      </form>
    </div>
  )
}

export function Allowance() {
  const load = useCallback(() => api.allowance(), [])
  const { data, error, loading, reload } = useApiData(load)
  const settingsLoad = useCallback(() => api.orgSettings(), [])
  const settings = useApiData(settingsLoad)
  const { me } = useAuth()
  const admin = me?.staff_role === 'admin'
  const [topup, setTopup] = useState<AllowanceRow | null>(null)

  return (
    <section className="stack">
      <PageHead
        title="Monthly allowance"
        intro="What each account may spend this month, and any credit added on top."
      />
      {error ? <LoadError message={error} onRetry={reload} /> : null}
      {settings.error ? (
        <LoadError message={settings.error} onRetry={settings.reload} />
      ) : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {settings.data ? (
        <OrgSettingsCard
          initial={settings.data}
          admin={admin}
          onSaved={() => {
            reload()
            settings.reload()
          }}
        />
      ) : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No accounts yet.">
              Allowances appear here once people have accounts.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="allowance-table" className="responsive-table">
                <thead>
                  <tr>
                    <th>Person</th>
                    <th>Period</th>
                    <th>Allowance</th>
                    <th>Credit added</th>
                    <th>Spent</th>
                    <th>Left</th>
                    <th>Status</th>
                    <th>Rules</th>
                    <th><span className="sr-only">Actions</span></th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((row) => (
                    <tr key={row.account_id}>
                      <td data-label="Person">{row.email ?? row.display_name}</td>
                      <td data-label="Period">
                        {periodLabel(row.period_start, row.period_end)}
                      </td>
                      <td data-label="Allowance">
                        {moneyWithCredits(row.allowance_cents)}
                      </td>
                      <td data-label="Credit added">
                        {moneyWithCredits(row.topup_cents)}
                      </td>
                      <td data-label="Spent">{moneyWithCredits(row.spend_cents)}</td>
                      <td data-label="Left">{moneyWithCredits(row.balance_cents)}</td>
                      <td data-label="Status">
                        {row.state === 'grace' &&
                        row.allowance_cents === 0 &&
                        row.topup_cents === 0 ? (
                          <Pill tone="off">No limit</Pill>
                        ) : (
                          <Pill tone={STATE[row.state].tone}>
                            {STATE[row.state].label}
                          </Pill>
                        )}
                      </td>
                      <td data-label="Rules">
                        {row.mode === 'enforce' ? 'Stop at the limit' : 'Only tell me'}
                      </td>
                      <td className="actions" data-label="Actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => setTopup(row)}
                        >
                          Add credit
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}

      {topup ? (
        <TopupDrawer
          row={topup}
          onClose={() => setTopup(null)}
          onDone={reload}
        />
      ) : null}
    </section>
  )
}
