import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { money } from './format'
import { Drawer, Empty, PageHead, Pill, type Tone } from './ui'
import { useApiData } from './useApiData'
import type { AllowanceRow } from './types'

const STATE: Record<AllowanceRow['state'], { label: string; tone: Tone }> = {
  ok: { label: 'Within allowance', tone: 'ready' },
  reminded: { label: 'Reminder sent', tone: 'warn' },
  grace: { label: 'Grace period', tone: 'warn' },
  cutoff: { label: 'Cut off', tone: 'danger' },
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
        {error ? <p className="form-error">{error}</p> : null}
      </form>
    </Drawer>
  )
}

export function Allowance() {
  const load = useCallback(() => api.allowance(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [topup, setTopup] = useState<AllowanceRow | null>(null)

  return (
    <section className="stack">
      <PageHead
        title="Monthly allowance"
        intro="What each account may spend this month, and any credit added on top."
      />
      {error ? <p className="error-text">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No accounts yet.">
              Allowances appear here once people have accounts.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="allowance-table">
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
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {data.map((row) => (
                    <tr key={row.account_id}>
                      <td>{row.email ?? row.display_name}</td>
                      <td>
                        {row.period_start} → {row.period_end}
                      </td>
                      <td>{money(row.allowance_cents)}</td>
                      <td>{money(row.topup_cents)}</td>
                      <td>{money(row.spend_cents)}</td>
                      <td>{money(row.balance_cents)}</td>
                      <td>
                        <Pill tone={STATE[row.state].tone}>
                          {STATE[row.state].label}
                        </Pill>
                      </td>
                      <td>
                        {row.mode === 'enforce' ? 'Enforced' : 'Report only'}
                      </td>
                      <td className="actions">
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
