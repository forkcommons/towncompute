export function money(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`
}

/** Credits and dollars measure the same thing: one credit is one cent.
 * Residents see credits only; staff see dollars with credits in brackets. */
export function credits(cents: number): string {
  return `${Math.round(cents)} credits`
}

export function moneyWithCredits(cents: number): string {
  return `${money(cents)} (${credits(cents)})`
}

/** "Dec 4, 1:55 PM", or "Today 1:55 PM" for today. No seconds. */
export function when(iso: string | null): string {
  if (!iso) return '—'
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return '—'
  const now = new Date()
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  const time = date.toLocaleTimeString(undefined, {
    hour: 'numeric',
    minute: '2-digit',
  })
  if (sameDay) return `Today ${time}`
  return `${date.toLocaleDateString(undefined, {
    month: 'short',
    day: 'numeric',
  })}, ${time}`
}

/** A size in bytes as a short plain-language size, e.g. "2.5 GB". */
export function bytes(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value) || value < 0) return '—'
  if (value < 1024) return `${value} bytes`
  const units = ['KB', 'MB', 'GB', 'TB']
  let size = value / 1024
  let unit = 0
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024
    unit += 1
  }
  const rounded = size >= 10 ? size.toFixed(0) : size.toFixed(1)
  return `${rounded.replace(/\.0$/, '')} ${units[unit]}`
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
