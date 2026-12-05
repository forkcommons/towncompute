/** Helpers for the two-step sign-in and staff activity screens. */

/** Actions the staff activity log can record, with plain labels. */
export const AUDIT_ACTIONS: { value: string; label: string }[] = [
  { value: 'sign_in', label: 'Sign-in' },
  { value: 'sign_in_failure', label: 'Wrong password' },
  { value: 'two_step_enabled', label: 'Two-step turned on' },
  { value: 'two_step_disabled', label: 'Two-step turned off' },
  { value: 'two_step_reset', label: 'Two-step reset by an admin' },
  { value: 'locked_out', label: 'Locked out' },
  { value: 'unlocked', label: 'Unlocked' },
  { value: 'staff_invited', label: 'Staff invited' },
  { value: 'staff_removed', label: 'Staff removed' },
  { value: 'staff_password_reset', label: 'Password reset link made' },
  { value: 'member_paused', label: 'Member paused' },
  { value: 'member_restored', label: 'Member restored' },
  { value: 'member_removed', label: 'Member removed' },
  { value: 'guest_invite_created', label: 'Guest invite created' },
  { value: 'allowance_changed', label: 'Allowance changed' },
  { value: 'settings_changed', label: 'Settings changed' },
  { value: 'backup_provider_added', label: 'Backup service added' },
  { value: 'backup_provider_edited', label: 'Backup service edited' },
  { value: 'backup_provider_removed', label: 'Backup service removed' },
  { value: 'support_bundle', label: 'Support bundle downloaded' },
]

export function auditActionLabel(action: string): string {
  return AUDIT_ACTIONS.find((entry) => entry.value === action)?.label ?? action
}

/** Build the query string the list and the CSV download share. */
export function auditFilters(
  filters: { staffId?: string; action?: string; page?: number },
  withPage: boolean,
): string {
  const query = new URLSearchParams()
  if (filters.staffId) query.set('staff_id', filters.staffId)
  if (filters.action) query.set('action', filters.action)
  if (withPage && filters.page && filters.page > 1) {
    query.set('page', String(filters.page))
  }
  return query.toString()
}

/**
 * True when the typed text can be sent: six digits, or a full recovery code
 * (twelve letters and digits, spaces and dashes ignored).
 */
export function validTwoStepCode(value: string): boolean {
  const digits = value.replace(/[^0-9]/g, '')
  if (/^[0-9\s-]+$/.test(value.trim()) && digits.length === 6) return true
  const recovery = value.replace(/[^A-Za-z0-9]/g, '')
  return recovery.length === 12
}

/** "Locked until 14:32" in the reader's local time. */
export function lockedUntil(iso: string): string {
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return 'later'
  return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })
}

/** Same grouping the service uses: four characters at a time. */
export function groupSecret(secret: string): string {
  return (secret.match(/.{1,4}/g) ?? []).join(' ')
}
