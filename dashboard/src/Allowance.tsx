import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { money } from './format'
import { useApiData } from './useApiData'
import type { AllowanceRow } from './types'

function TopupForm({
  accountId,
  onDone,
  onError,
}: {
  accountId: string
  onDone: () => void
  onError: (message: string) => void
}) {
  const [dollars, setDollars] = useState('')
  const [busy, setBusy] = useState(false)

  async function submit(event: FormEvent) {
    event.preventDefault()
    const amount = Number.parseFloat(dollars)
    if (!Number.isFinite(amount) || amount <= 0) {
      onError('Enter a positive dollar amount')
      return
    }
    setBusy(true)
    try {
      await api.topup(accountId, Math.round(amount * 100))
      setDollars('')
      onDone()
    } catch (cause) {
      onError(cause instanceof Error ? cause.message : 'Top-up failed')
    } finally {
      setBusy(false)
    }
  }

  return (
    <form className="topup" onSubmit={submit}>
      <input
        type="number"
        min="0.01"
        step="0.01"
        placeholder="Amount ($)"
        aria-label="Top-up amount in dollars"
        value={dollars}
        onChange={(event) => setDollars(event.target.value)}
        required
      />
      <button type="submit" disabled={busy}>
        {busy ? 'Adding…' : 'Top up'}
      </button>
    </form>
  )
}

export function Allowance() {
  const load = useCallback(() => api.allowance(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [actionError, setActionError] = useState<string | null>(null)

  return (
    <section>
      <h1>Allowance</h1>
      <p className="muted">
        Current period per account. Spend is the sum of usage receipts in the
        period.
      </p>
      {error ? <p className="error">{error}</p> : null}
      {actionError ? <p className="error">{actionError}</p> : null}
      {loading && !data ? <p>Loading…</p> : null}
      {data && data.length === 0 ? (
        <p className="muted">No accounts yet.</p>
      ) : null}
      {data && data.length > 0 ? (
        <table data-testid="allowance-table">
          <thead>
            <tr>
              <th>Account</th>
              <th>Period</th>
              <th>Allowance</th>
              <th>Top-up balance</th>
              <th>Spent</th>
              <th>Balance</th>
              <th>State</th>
              <th>Mode</th>
              <th>Top up</th>
            </tr>
          </thead>
          <tbody>
            {data.map((row: AllowanceRow) => (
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
                  <span className={`badge ${row.state}`}>{row.state}</span>
                </td>
                <td>{row.mode}</td>
                <td>
                  <TopupForm
                    accountId={row.account_id}
                    onDone={() => {
                      setActionError(null)
                      reload()
                    }}
                    onError={setActionError}
                  />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      ) : null}
    </section>
  )
}
