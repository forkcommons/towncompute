// Small pure helpers for the "Your machines" page: numbers, names and times
// written the way a non-technical staff member reads them.

const GIB = 1024 * 1024 * 1024

/** Bytes to a whole number of GB, or an empty string when there is no value. */
export function bytesToGb(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes) || bytes <= 0) {
    return ''
  }
  return String(Math.round(bytes / GIB))
}

/**
 * A typed GB value to bytes. `''` means "automatic" (null); anything that is
 * not a positive whole number is `undefined` so the caller can show an error.
 */
export function gbToBytes(value: string): number | null | undefined {
  const trimmed = value.trim()
  if (trimmed === '') return null
  if (!/^\d+$/.test(trimmed)) return undefined
  const gb = Number(trimmed)
  if (!Number.isFinite(gb) || gb <= 0) return undefined
  return gb * GIB
}

/** A nickname is required and has to fit on one line. */
export function validateNickname(value: string): string | null {
  const trimmed = value.trim()
  if (trimmed === '') return 'Type a name for this computer.'
  if (trimmed.length > 80) return 'Keep the name to 80 characters or fewer.'
  return null
}

/** A folder path must be typed, and has to look like a path. */
export function validateFolderPath(value: string): string | null {
  const trimmed = value.trim()
  if (trimmed === '') return 'Type the folder path first.'
  if (trimmed.length < 2) return 'That does not look like a folder path.'
  return null
}

/** LUCID's heat limit is 40 to 105 degrees Celsius; blank means no limit. */
export function validateThermalLimit(value: string): string | null {
  const trimmed = value.trim()
  if (trimmed === '') return null
  const degrees = Number(trimmed)
  if (!Number.isFinite(degrees) || degrees < 40 || degrees > 105) {
    return 'Use a heat limit between 40 and 105 degrees, or leave it blank.'
  }
  return null
}

/** Peer ids are long; the first and last few characters are enough to tell
 * two computers apart. A nickname wins when staff gave one. */
export function peerLabel(peer: {
  peer_id: string
  nickname?: string | null
}): string {
  const nickname = peer.nickname?.trim()
  return nickname || 'Unnamed computer'
}

/** The name that the own engine saves with each answer from a helper. */
export function helperName(peer_id: string): string {
  return `helper ${peer_id.slice(0, 8)}`
}

/** Why a model on this computer cannot run here, or null when it can. */
export function cannotRun(model: {
  fits_hardware: boolean
  blocked_by?: string | null
  unreadable?: boolean
}): string | null {
  if (model.fits_hardware) return null
  if (model.unreadable) return 'the AI engine cannot read this type of model file'
  return model.blocked_by
    ? `no room beside ${model.blocked_by}, which always stays loaded`
    : 'too large for this computer'
}

/** The one sentence to show when LUCID says a restart is needed. */
export function restartNotice(required: boolean | null | undefined): string | null {
  return required
    ? 'Restart needed: close and reopen the AI engine, or restart this computer, for this change to take effect.'
    : null
}

/** "In 15 minutes" style for an invitation's expiry time. */
export function expiryText(iso: string, now: Date = new Date()): string {
  const when = new Date(iso)
  if (Number.isNaN(when.getTime())) return iso
  const minutes = Math.round((when.getTime() - now.getTime()) / 60_000)
  if (minutes <= 0) return 'This code has expired.'
  if (minutes < 60) return `This code works for another ${minutes} minute${minutes === 1 ? '' : 's'}.`
  const hours = Math.round(minutes / 60)
  return `This code works for another ${hours} hour${hours === 1 ? '' : 's'}.`
}

/** A copy button's result phrase, used by the page's status line. */
export function copiedText(label: string): string {
  return `${label} copied. Paste it into the other computer.`
}
