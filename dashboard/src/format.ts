export function money(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`
}

export function when(iso: string | null): string {
  if (!iso) return '—'
  return new Date(iso).toLocaleString()
}

/**
 * A balance only means something when the organization enforces a cutoff and
 * an allowance or top-up exists behind it. Otherwise the chat page shows none.
 */
export function showsBalance(
  summary: {
    account_id: string | null
    allowance_enforced: boolean
    allowance_set: boolean
  } | null,
): boolean {
  return Boolean(
    summary &&
      summary.account_id &&
      summary.allowance_enforced &&
      summary.allowance_set,
  )
}
