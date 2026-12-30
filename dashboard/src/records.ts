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
    case 'start_over':
      return 'Person started over'
    case 'delete_unlocked':
      return 'Unlocked chats deleted'
    case 'staff_removed':
      return 'Staff member removed'
    case 'member_removed':
      return 'Member removed'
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
  return `Chats are deleted automatically after ${days} ${days === 1 ? 'day' : 'days'} with no new question.`
}

/** Who can read saved chats, and whose chats the next sign-in will lock. */
export function lockSummary(peopleNotLocked: number): string {
  const base =
    'The saved chats of members and guests are locked: staff cannot read or export them. Staff chats are not locked.'
  if (peopleNotLocked === 0) return base
  const people =
    peopleNotLocked === 1 ? '1 person still has' : `${peopleNotLocked} people still have`
  return `${base} ${people} chats that are not locked yet. They are locked the next time that person signs in and opens the chat page.`
}

function count(number: number, one: string, many: string): string {
  return `${number} ${number === 1 ? one : many}`
}

/** Unlocked chats that no sign-in will ever lock, or null when there are none. */
export function goneSummary(people: number, chats: number): string | null {
  if (people === 0) return null
  const who = `${count(people, 'person', 'people')} who can no longer sign in`
  return `${who} (removed members and guests whose access ended) still ${
    people === 1 ? 'has' : 'have'
  } ${count(chats, 'chat', 'chats')} without a lock. Nothing will lock them. Anyone who can read the database or an old backup can read them.`
}

/** The confirm for deleting those chats. */
export function goneWarning(people: number, chats: number): string {
  return `This deletes ${count(chats, 'chat', 'chats')} of ${count(
    people,
    'person',
    'people',
  )} for good. This cannot be undone. Check first that none of them is under a legal hold or part of an open records request. Older backups still hold these chats.`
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
