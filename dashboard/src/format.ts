export function money(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`
}

export function when(iso: string | null): string {
  if (!iso) return '—'
  return new Date(iso).toLocaleString()
}
