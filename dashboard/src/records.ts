import type { RecordsAction, RecordsPreview } from './types'

/** Plain words for one records log action. */
export function actionLabel(action: RecordsAction | string): string {
  switch (action) {
    case 'retention_delete':
      return 'Retention deletion'
    case 'export':
      return 'Export'
    case 'delete_on_request':
      return 'Deleted on request'
    case 'invite_reset':
      return 'Invite password reset'
    default:
      return action
  }
}

/** One sentence saying what the current rule does, for the Records screen. */
export function retentionSummary(
  keepHistory: boolean,
  days: number | null,
): string {
  if (!keepHistory) {
    return 'Chat history is off. New chats are not saved.'
  }
  if (days === null) {
    return 'Chats are kept until a person deletes them.'
  }
  return `Chats are deleted automatically after ${days} ${days === 1 ? 'day' : 'days'}.`
}

/** Who can read saved chats, and how many people are still without a lock. */
export function lockSummary(peopleNotLocked: number): string {
  const base =
    'The saved chats of members and guests are locked: staff cannot read or export them. Staff chats are not locked.'
  if (peopleNotLocked === 0) return base
  const people =
    peopleNotLocked === 1 ? '1 person still has' : `${peopleNotLocked} people still have`
  return `${base} ${people} chats that are not locked, because they have not signed in since the update.`
}

/** The confirmation sentence shown when saving a rule would delete chats. */
export function deleteWarning(preview: RecordsPreview): string {
  const chats = `${preview.chats} ${preview.chats === 1 ? 'chat' : 'chats'}`
  const messages = `${preview.messages} ${preview.messages === 1 ? 'message' : 'messages'}`
  return `Saving this deletes ${chats} (${messages}). Usage receipts are kept. This cannot be undone.`
}

/** Parse the retention field: empty keeps chats until deleted. */
export function parseDays(value: string): number | null | 'invalid' {
  const trimmed = value.trim()
  if (trimmed === '') return null
  if (!/^\d+$/.test(trimmed)) return 'invalid'
  const days = Number.parseInt(trimmed, 10)
  if (!Number.isInteger(days) || days < 1) return 'invalid'
  return days
}
