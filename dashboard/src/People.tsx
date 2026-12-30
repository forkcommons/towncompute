import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import { when } from './format'
import { Drawer, Empty, LoadError, Modal, PageHead, Pill, type Tone } from './ui'
import { useApiData } from './useApiData'
import { copyText } from './clipboard'
import type {
  MemberInvite,
  PendingInvite,
  Person,
  ResentInvite,
  ToolKey,
} from './types'

/** Plain words for who someone is: staff role first, then person kind. */
function roleLabel(person: Person): string {
  if (person.role === 'staff') {
    return person.staff_role === 'admin' ? 'Admin' : 'Staff'
  }
  if (person.role === 'member') return 'Member'
  return 'Guest'
}

const STATUS: Record<Person['status'], { label: string; tone: Tone }> = {
  active: { label: 'Active', tone: 'ready' },
  suspended: { label: 'Paused', tone: 'warn' },
  removed: { label: 'Removed', tone: 'off' },
}

function StatusChip({ status }: { status: Person['status'] }) {
  const chip = STATUS[status] ?? STATUS.active
  return <Pill tone={chip.tone}>{chip.label}</Pill>
}

const RESET_WARNING =
  'This resets the person\u2019s password. Their locked chats stay. A member needs their backup code to open them. A guest without a backup code must open this link in the same browser they chat in: only that browser can open their chats. Saved chats that are not locked yet will be deleted.'

function InviteMemberDrawer({
  admin,
  emailConfigured,
  existingEmails,
  onClose,
  onInvited,
}: {
  admin: boolean
  emailConfigured: boolean
  existingEmails: string[]
  onClose: () => void
  onInvited: (invite: MemberInvite) => void
}) {
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [alsoEmail, setAlsoEmail] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const existingMember =
    emailValid && existingEmails.includes(email.trim().toLowerCase())

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!emailValid || busy) return
    setBusy(true)
    setError(null)
    try {
      const invite = await api.inviteMember(
        email.trim(),
        name.trim() || undefined,
        alsoEmail && emailConfigured,
      )
      onInvited(invite)
      onClose()
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'Could not make this invite',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Add a member"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="member-invite-form"
            className="btn btn-primary"
            disabled={busy || !emailValid || (existingMember && !admin)}
          >
            {busy ? 'Making…' : 'Make invite link'}
          </button>
        </>
      }
    >
      <form
        id="member-invite-form"
        className="stack"
        onSubmit={(event) => void submit(event)}
      >
        <p className="muted small">
          This makes a one-time link. The person chooses their name and a
          password, then goes straight to the chat page. The link lasts 7 days.
        </p>
        {existingMember ? (
          <p className="notice notice-warn" role="alert">
            {admin
              ? RESET_WARNING
              : 'This person already has a sign-in. Only an administrator can reset it.'}
          </p>
        ) : null}
        <div className="field">
          <label htmlFor="member-invite-email">
            Email<span className="required">*</span>
          </label>
          <input
            id="member-invite-email"
            type="email"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            aria-invalid={email !== '' && !emailValid ? 'true' : undefined}
            aria-describedby={
              email !== '' && !emailValid ? 'member-invite-email-error' : undefined
            }
          />
          {email !== '' && !emailValid ? (
            <span id="member-invite-email-error" className="field-error">
              Enter a valid email address.
            </span>
          ) : null}
        </div>
        <div className="field">
          <label htmlFor="member-invite-name">Name (optional)</label>
          <input
            id="member-invite-name"
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        {emailConfigured ? (
          <label className="check-row">
            <input
              type="checkbox"
              checked={alsoEmail}
              onChange={(event) => setAlsoEmail(event.target.checked)}
            />
            Also email the invite
          </label>
        ) : (
          <p className="muted small">
            Email is not set up. Copy the link and send it yourself.
          </p>
        )}
        {error ? <p className="form-error" role="alert">{error}</p> : null}
      </form>
    </Drawer>
  )
}

function RemoveMemberModal({
  person,
  busy,
  error,
  onCancel,
  onConfirm,
}: {
  person: Person
  busy: boolean
  error: string | null
  onCancel: () => void
  onConfirm: () => void
}) {
  return (
    <Modal
      title={`Remove ${person.display_name}?`}
      onClose={onCancel}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onCancel}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-danger"
            disabled={busy}
            onClick={onConfirm}
          >
            {busy ? 'Removing…' : 'Remove'}
          </button>
        </>
      }
    >
      <p>
        {person.display_name} will be signed out and cannot sign in again with
        this account. Their chats and usage records are kept; your Records rule
        still deletes old chats. You can invite the same email address again,
        which makes a new, empty account. The new account cannot see the old
        chats.
      </p>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
    </Modal>
  )
}

function downloadBlob(blob: Blob, fileName: string) {
  const url = URL.createObjectURL(blob)
  const link = document.createElement('a')
  link.href = url
  link.download = fileName
  document.body.appendChild(link)
  link.click()
  link.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

/** Export one person's records for a records request. A reason is required. */
function ExportRecordsModal({
  person,
  onClose,
  onDone,
}: {
  person: Person
  onClose: () => void
  onDone: (note: string) => void
}) {
  const [reason, setReason] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const valid = reason.trim() !== ''

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      const { blob, fileName } = await api.exportPersonRecords(
        person.id,
        reason.trim(),
      )
      downloadBlob(blob, fileName)
      onDone(`Exported the records for ${person.display_name}.`)
      onClose()
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'The export could not be made',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal
      title={`Export records for ${person.display_name}?`}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="export-records-form"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Preparing…' : 'Export records'}
          </button>
        </>
      }
    >
      <form
        id="export-records-form"
        className="stack"
        onSubmit={(event) => void submit(event)}
      >
        <p className="muted small">
          Makes a ZIP with this person&apos;s usage receipts, profile and chats,
          for a public-records or other legal request. Staff chats are included
          in full. For members and guests the export has only how many chats
          there are and their dates, not the text. The export is written in the
          records log with the reason you type.
        </p>
        <div className="field">
          <label htmlFor="export-reason">
            Reason<span className="required">*</span>
          </label>
          <input
            id="export-reason"
            type="text"
            value={reason}
            onChange={(event) => setReason(event.target.value)}
            placeholder="For example: request PR-2026-77"
            aria-invalid={!valid && reason !== '' ? 'true' : undefined}
          />
          <span className="field-help">
            The request number or who asked, so the log shows why.
          </span>
        </div>
        {error ? <p className="form-error" role="alert">{error}</p> : null}
      </form>
    </Modal>
  )
}

/** Delete one person's chat history on request; usage receipts stay. */
function DeleteChatsModal({
  person,
  onClose,
  onDone,
}: {
  person: Person
  onClose: () => void
  onDone: (note: string) => void
}) {
  const [reason, setReason] = useState('')
  const [confirming, setConfirming] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const valid = reason.trim() !== ''

  async function remove() {
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      const result = await api.deletePersonChats(person.id, reason.trim())
      onDone(
        `Deleted ${result.deleted_chats} ${
          result.deleted_chats === 1 ? 'chat' : 'chats'
        } for ${person.display_name}. Usage receipts were kept.`,
      )
      onClose()
    } catch (cause) {
      setError(
        cause instanceof Error ? cause.message : 'The chats could not be deleted',
      )
    } finally {
      setBusy(false)
    }
  }

  return (
    <Modal
      title={
        confirming
          ? `Delete the chat history for ${person.display_name}?`
          : `Delete chat history for ${person.display_name}`
      }
      onClose={onClose}
      footer={
        confirming ? (
          <>
            <button
              type="button"
              className="btn btn-secondary"
              disabled={busy}
              onClick={() => setConfirming(false)}
            >
              Keep the chats
            </button>
            <button
              type="button"
              className="btn btn-danger"
              disabled={busy}
              onClick={() => void remove()}
            >
              {busy ? 'Deleting…' : 'Delete the chat history'}
            </button>
          </>
        ) : (
          <>
            <button type="button" className="btn btn-secondary" onClick={onClose}>
              Cancel
            </button>
            <button
              type="button"
              className="btn btn-danger"
              disabled={!valid}
              onClick={() => setConfirming(true)}
            >
              Continue
            </button>
          </>
        )
      }
    >
      {confirming ? (
        <div className="stack">
          <p>
            This deletes every chat and message for {person.display_name}. This
            cannot be undone.
          </p>
          <p className="muted small">
            Usage receipts are kept, because they are the organization&apos;s
            billing records. The deletion is written in the records log.
          </p>
          <p className="small">
            Reason: <strong>{reason.trim()}</strong>
          </p>
        </div>
      ) : (
        <div className="stack">
          <p className="muted small">
            Deletes this person&apos;s chats and messages. Usage receipts are
            kept. The deletion is written in the records log with the reason you
            type.
          </p>
          <div className="field">
            <label htmlFor="delete-chats-reason">
              Reason<span className="required">*</span>
            </label>
            <input
              id="delete-chats-reason"
              type="text"
              value={reason}
              onChange={(event) => setReason(event.target.value)}
              placeholder="For example: request PR-2026-78"
            />
          </div>
        </div>
      )}
      {error ? <p className="form-error" role="alert">{error}</p> : null}
    </Modal>
  )
}

/** The collapsed home for tool keys, admins only. */
function AdvancedKeys({
  people,
  onMade,
}: {
  people: Person[]
  onMade: (key: ToolKey) => void
}) {
  const [busyId, setBusyId] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)

  async function make(person: Person) {
    setBusyId(person.id)
    setError(null)
    try {
      onMade(await api.createToolKey(person.id))
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not make a key')
    } finally {
      setBusyId(null)
    }
  }

  const candidates = people.filter((person) => person.status !== 'removed')
  return (
    <details className="advanced-keys" data-testid="advanced-keys">
      <summary>Advanced: keys for tools</summary>
      <p className="muted small">
        Keys are for tools such as the VS Code plugin. When a tool asks a
        question, it acts as the person. Keys are never shown after they are
        made.
      </p>
      {error ? <p className="error-text" role="alert">{error}</p> : null}
      <ul className="plain-list">
        {candidates.map((person) => (
          <li key={person.id}>
            <span>
              {person.display_name} <span className="muted">({roleLabel(person)})</span>
            </span>
            <span className="row-actions">
              {person.has_tool_key ? <Pill tone="ready">Key set</Pill> : null}
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={busyId === person.id}
                onClick={() => void make(person)}
              >
                {busyId === person.id
                  ? 'Making…'
                  : person.has_tool_key
                    ? 'New tool key'
                    : 'Make tool key'}
              </button>
            </span>
          </li>
        ))}
      </ul>
    </details>
  )
}

export function People() {
  const { me } = useAuth()
  const admin = me?.staff_role === 'admin'
  const [showRemoved, setShowRemoved] = useState(false)
  const load = useCallback(() => api.people(showRemoved), [showRemoved])
  const { data, error, loading, reload } = useApiData(load)
  // Everyone, whatever "Show removed" says.
  const allPeople = useApiData(useCallback(() => api.people(true), []))
  const emailStatus = useApiData(useCallback(() => api.emailStatus(), []))
  const emailConfigured = emailStatus.data?.configured ?? false
  const invitesLoad = useCallback(() => api.pendingInvites(), [])
  const invites = useApiData(invitesLoad)
  const shareBase = useApiData(useCallback(() => api.shareBase(), []))
  const base = shareBase.data?.base ?? window.location.origin
  const noAddress = shareBase.data ? !shareBase.data.has_address : false
  const [resent, setResent] = useState<ResentInvite | null>(null)
  const [canceling, setCanceling] = useState<PendingInvite | null>(null)
  const [cancelBusy, setCancelBusy] = useState(false)
  const [cancelError, setCancelError] = useState<string | null>(null)
  const [inviteBusy, setInviteBusy] = useState<string | null>(null)
  // Who has a sign-in an invite would reset. A paused person is refused by the
  // hub, and a removed one gets a new, empty account: nothing is reset for them.
  const existingEmails = (allPeople.data ?? [])
    .filter((person) => person.status !== 'suspended' && person.status !== 'removed')
    .map((person) => (person.email ?? '').trim().toLowerCase())
    .filter((email) => email !== '')

  const [busyId, setBusyId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [inviting, setInviting] = useState(false)
  const [memberInvite, setMemberInvite] = useState<MemberInvite | null>(null)
  const [pausing, setPausing] = useState<Person | null>(null)
  const [removing, setRemoving] = useState<Person | null>(null)
  const [removeBusy, setRemoveBusy] = useState(false)
  const [removeError, setRemoveError] = useState<string | null>(null)
  const [toolKey, setToolKey] = useState<ToolKey | null>(null)
  const [resetting, setResetting] = useState<Person | null>(null)
  const [resetBusy, setResetBusy] = useState(false)
  const [resetError, setResetError] = useState<string | null>(null)
  const [exporting, setExporting] = useState<Person | null>(null)
  const [deletingChats, setDeletingChats] = useState<Person | null>(null)
  const [recordsNote, setRecordsNote] = useState<string | null>(null)
  const [emailing, setEmailing] = useState(false)
  const [inviteNote, setInviteNote] = useState<string | null>(null)

  // The text last copied, and the one that could not be. Both name the link
  // itself, so the next link does not start out as "Copied".
  const [copiedText, setCopiedText] = useState<string | null>(null)
  const [failedText, setFailedText] = useState<string | null>(null)
  const copyNote = (text: string) =>
    failedText === text ? (
    <p className="form-error" role="alert">
      Could not copy. Select the text and copy it yourself.
    </p>
    ) : null

  async function copy(text: string) {
    const done = await copyText(text)
    setCopiedText(done ? text : null)
    setFailedText(done ? null : text)
  }

  async function changeStatus(
    person: Person,
    action: 'suspend' | 'restore',
  ) {
    setBusyId(person.id)
    setActionError(null)
    try {
      if (action === 'suspend') await api.suspendPerson(person.id)
      else await api.restorePerson(person.id)
      reload()
    } catch (cause) {
      setActionError(
        cause instanceof Error
          ? cause.message
          : action === 'suspend'
            ? 'Could not pause this member'
            : 'Could not restore this member',
      )
    } finally {
      setBusyId(null)
    }
  }

  async function confirmRemove() {
    if (!removing) return
    setRemoveBusy(true)
    setRemoveError(null)
    try {
      await api.removePerson(removing.id)
      setRemoving(null)
      reload()
    } catch (cause) {
      setRemoveError(
        cause instanceof Error ? cause.message : 'Could not remove this member',
      )
    } finally {
      setRemoveBusy(false)
    }
  }

  /** A reset is a new invite for the same email address. */
  async function confirmReset() {
    if (!resetting?.email) return
    setResetBusy(true)
    setResetError(null)
    try {
      const invite = await api.inviteMember(resetting.email, resetting.display_name, false)
      setResetting(null)
      setInviteNote(null)
      setMemberInvite(invite)
      invites.reload()
    } catch (cause) {
      setResetError(cause instanceof Error ? cause.message : 'Could not make this link')
    } finally {
      setResetBusy(false)
    }
  }

  async function emailInvite(invite: MemberInvite) {
    setEmailing(true)
    setInviteNote(null)
    try {
      await api.emailMemberInvite(invite.token)
      setInviteNote('The invite email was sent.')
    } catch (cause) {
      setInviteNote(
        cause instanceof Error
          ? cause.message
          : 'The invite email could not be sent.',
      )
    } finally {
      setEmailing(false)
    }
  }

  async function resendInvite(invite: PendingInvite, showLink: boolean) {
    setInviteBusy(invite.id)
    setInviteNote(null)
    try {
      const result = await api.resendInvite(invite.id)
      invites.reload()
      if (showLink) {
        setResent(result)
      } else if (result.email_sent) {
        setInviteNote(`The invite email was sent again to ${result.email}.`)
      } else {
        setResent(result)
      }
    } catch (cause) {
      setInviteNote(
        cause instanceof Error ? cause.message : 'The invite could not be sent again',
      )
    } finally {
      setInviteBusy(null)
    }
  }

  async function confirmCancelInvite() {
    if (!canceling) return
    setCancelBusy(true)
    setCancelError(null)
    try {
      await api.cancelInvite(canceling.id)
      setCanceling(null)
      invites.reload()
    } catch (cause) {
      setCancelError(
        cause instanceof Error ? cause.message : 'The invite could not be cancelled',
      )
    } finally {
      setCancelBusy(false)
    }
  }

  const inviteLink = memberInvite
    ? `${base}/accept-member-invite/${memberInvite.token}`
    : ''
  const resentLink = resent
    ? `${base}/accept-member-invite/${resent.token}`
    : ''

  return (
    <section className="stack">
      <PageHead
        title="People"
        intro="Everyone who can chat. Pause someone to stop them at once; remove them to take away their sign-in."
        actions={
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setInviting(true)}
          >
            Add a member
          </button>
        }
      />
      {error ? <LoadError message={error} onRetry={reload} /> : null}
      {actionError ? <p className="error-text" role="alert">{actionError}</p> : null}
      {recordsNote ? (
        <p className="small" role="status" data-testid="records-note">
          {recordsNote}
        </p>
      ) : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {invites.data && invites.data.length > 0 ? (
        <section className="card stack" aria-labelledby="waiting-heading">
          <div>
            <h2 id="waiting-heading">Waiting to join</h2>
            <p className="muted small">
              These people were invited but have not chosen a password yet. Send
              the link again or cancel the invite.
            </p>
            {inviteNote ? (
              <p className="muted small" role="status">
                {inviteNote}
              </p>
            ) : null}
          </div>
          <div className="table-scroll">
            <table data-testid="waiting-table" className="responsive-table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Email</th>
                  <th>Sent</th>
                  <th>Expires</th>
                  <th><span className="sr-only">Actions</span></th>
                </tr>
              </thead>
              <tbody>
                {invites.data.map((invite) => (
                  <tr key={invite.id}>
                    <td data-label="Name">
                      {/* One block, so a phone does not pull the two lines apart. */}
                      <div>
                        {invite.display_name ?? '—'}
                        <span className="muted small block">
                          {invite.emailed ? 'Emailed' : 'Link copied, not emailed'}
                        </span>
                      </div>
                    </td>
                    <td data-label="Email">{invite.email}</td>
                    <td data-label="Sent">{when(invite.sent_at)}</td>
                    <td data-label="Expires">{when(invite.expires_at)}</td>
                    <td className="actions" data-label="Actions">
                      <span className="row-actions">
                        {emailConfigured ? (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={inviteBusy === invite.id}
                            onClick={() => void resendInvite(invite, false)}
                          >
                            {inviteBusy === invite.id ? 'Sending…' : 'Send again'}
                          </button>
                        ) : null}
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={inviteBusy === invite.id}
                          onClick={() => void resendInvite(invite, true)}
                        >
                          Copy new link
                        </button>
                        <button
                          type="button"
                          className="btn btn-danger btn-sm"
                          onClick={() => {
                            setInviteNote(null)
                            setCancelError(null)
                            setCanceling(invite)
                          }}
                        >
                          Cancel invite
                        </button>
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      ) : null}

      <label className="check-row filter-row">
        <input
          type="checkbox"
          checked={showRemoved}
          onChange={(event) => setShowRemoved(event.target.checked)}
        />
        Show removed
      </label>

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No people yet.">
              People appear here once they join.
            </Empty>
          ) : (
            <div
              className="table-scroll"
              tabIndex={0}
              role="region"
              aria-label="People table"
            >
              <table data-testid="people-table" className="responsive-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Email</th>
                    <th>Status</th>
                    <th>Last used</th>
                    <th><span className="sr-only">Actions</span></th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((person) => (
                    <tr
                      key={person.id}
                      className={person.status === 'removed' ? 'removed-row' : undefined}
                    >
                      <td data-label="Name">
                        {/* One block, so a phone does not pull the parts apart. */}
                        <div>
                          <span className="person-name">{person.display_name}</span>
                          <span className="muted small person-role"> · {roleLabel(person)}</span>
                          {person.status === 'removed' ? (
                            <span className="muted small block">
                              Old account, removed. It cannot sign in.
                            </span>
                          ) : null}
                        </div>
                      </td>
                      <td
                        data-label="Email"
                        className={person.status === 'removed' && !person.former_email ? 'no-address' : undefined}
                      >
                        {person.former_email ? `was ${person.former_email}` : (person.email ?? '—')}
                      </td>
                      <td data-label="Status">
                        <StatusChip status={person.status} />
                      </td>
                      <td data-label="Last used">{when(person.last_used)}</td>
                      <td className="actions" data-label="Actions">
                        {person.role === 'member' || admin ? (
                          <details className="row-menu">
                            <summary className="btn btn-secondary btn-sm">
                              Actions
                            </summary>
                            <div className="row-menu-list">
                              {person.role === 'member' && person.status === 'active' ? (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-sm"
                                  disabled={busyId === person.id}
                                  onClick={() => setPausing(person)}
                                >
                                  Pause
                                </button>
                              ) : null}
                              {person.role === 'member' &&
                              person.status === 'suspended' ? (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-sm"
                                  disabled={busyId === person.id}
                                  onClick={() => void changeStatus(person, 'restore')}
                                >
                                  Restore
                                </button>
                              ) : null}
                              {person.role === 'member' &&
                              person.status !== 'removed' ? (
                                <button
                                  type="button"
                                  className="btn btn-danger btn-sm"
                                  onClick={() => {
                                    setRemoveError(null)
                                    setRemoving(person)
                                  }}
                                >
                                  Remove
                                </button>
                              ) : null}
                              {admin &&
                              person.role === 'member' &&
                              person.status !== 'removed' &&
                              person.status !== 'suspended' &&
                              person.email ? (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-sm"
                                  onClick={() => {
                                    setResetError(null)
                                    setResetting(person)
                                  }}
                                >
                                  Reset password
                                </button>
                              ) : null}
                              {admin ? (
                                <>
                                  <button
                                    type="button"
                                    className="btn btn-secondary btn-sm"
                                    onClick={() => {
                                      setRecordsNote(null)
                                      setExporting(person)
                                    }}
                                  >
                                    Export records
                                  </button>
                                  <button
                                    type="button"
                                    className="btn btn-danger btn-sm"
                                    onClick={() => {
                                      setRecordsNote(null)
                                      setDeletingChats(person)
                                    }}
                                  >
                                    Delete chat history
                                  </button>
                                </>
                              ) : null}
                            </div>
                          </details>
                        ) : (
                          <span className="muted small">—</span>
                        )}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}

      {admin && data ? (
        <AdvancedKeys people={data} onMade={setToolKey} />
      ) : null}

      {pausing ? (
        <Modal
          title="Pause this member?"
          onClose={() => setPausing(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPausing(null)}
              >
                Keep access
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busyId === pausing.id}
                onClick={() => {
                  const person = pausing
                  setPausing(null)
                  void changeStatus(person, 'suspend')
                }}
              >
                {busyId === pausing.id ? 'Pausing…' : 'Pause access'}
              </button>
            </>
          }
        >
          <p>
            <strong>{pausing.display_name}</strong> will be signed out and cannot
            chat until a staff member restores them.
          </p>
        </Modal>
      ) : null}

      {canceling ? (
        <Modal
          title="Cancel this invite?"
          onClose={() => setCanceling(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setCanceling(null)}
              >
                Keep the invite
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={cancelBusy}
                onClick={() => void confirmCancelInvite()}
              >
                {cancelBusy ? 'Cancelling…' : 'Cancel invite'}
              </button>
            </>
          }
        >
          <p>
            Cancel the invite for {canceling.email}? Their link stops working.
            You can invite them again later.
          </p>
          {cancelError ? (
            <p className="form-error" role="alert">
              {cancelError}
            </p>
          ) : null}
        </Modal>
      ) : null}

      {resent ? (
        <Modal
          title="New invite link"
          onClose={() => setResent(null)}
          footer={
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setResent(null)}
            >
              Done
            </button>
          }
        >
          <p className="muted small">
            Send this new link to {resent.email}. The old link no longer works.
            It works once, for 7 days.
            {resent.email_sent ? ' The invite email was also sent.' : ''}
          </p>
          {noAddress ? (
            <p className="notice notice-warn" role="alert">
              Set the address first, or this link only works on this computer.
            </p>
          ) : null}
          <div className="invite-link" data-testid="resent-invite-link">
            <input
              type="text"
              readOnly
              aria-label="New member invite link"
              value={resentLink}
              onFocus={(event) => event.target.select()}
            />
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void copy(resentLink)}
            >
              {copiedText === resentLink ? 'Copied' : 'Copy'}
            </button>
          </div>
          {copyNote(resentLink)}
        </Modal>
      ) : null}

      {inviting ? (
        <InviteMemberDrawer
          admin={admin}
          emailConfigured={emailConfigured}
          existingEmails={existingEmails}
          onClose={() => setInviting(false)}
          onInvited={(invite) => {
            setInviteNote(
              invite.email_sent
                ? 'The invite email was sent.'
                : invite.email_error
                  ? invite.email_error
                  : null,
            )
            setMemberInvite(invite)
            invites.reload()
          }}
        />
      ) : null}

      {resetting ? (
        <Modal
          title={`Reset the password for ${resetting.display_name}?`}
          onClose={() => setResetting(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setResetting(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={resetBusy}
                onClick={() => void confirmReset()}
              >
                {resetBusy ? 'Making…' : 'Make reset link'}
              </button>
            </>
          }
        >
          <p>{RESET_WARNING}</p>
          {resetError ? <p className="form-error" role="alert">{resetError}</p> : null}
        </Modal>
      ) : null}

      {removing ? (
        <RemoveMemberModal
          person={removing}
          busy={removeBusy}
          error={removeError}
          onCancel={() => setRemoving(null)}
          onConfirm={() => void confirmRemove()}
        />
      ) : null}

      {memberInvite ? (
        <Modal
          title="Member invite link"
          onClose={() => setMemberInvite(null)}
          footer={
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setMemberInvite(null)}
            >
              Done
            </button>
          }
        >
          <p className="muted small">
            Send this link to {memberInvite.email}. It works once, for 7 days.
          </p>
          {noAddress ? (
            <p className="notice notice-warn" role="alert">
              Set the address first, or this link only works on this computer.
            </p>
          ) : null}
          <div className="invite-link" data-testid="member-invite-link">
            <input
              type="text"
              readOnly
              aria-label="Member invite link"
              value={inviteLink}
              onFocus={(event) => event.target.select()}
            />
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void copy(inviteLink)}
            >
              {copiedText === inviteLink ? 'Copied' : 'Copy'}
            </button>
            <span className="sr-only" role="status" aria-live="polite">
              {copiedText === inviteLink ? 'Invite link copied' : ''}
            </span>
            {emailConfigured ? (
              <button
                type="button"
                className="btn btn-secondary"
                disabled={emailing}
                onClick={() => void emailInvite(memberInvite)}
              >
                {emailing ? 'Sending…' : 'Email it'}
              </button>
            ) : null}
          </div>
          {!emailConfigured ? (
            <p className="muted small">
              Email is not set up. Copy the link and send it yourself.
            </p>
          ) : null}
          {copyNote(inviteLink)}
          {inviteNote ? <p className="muted small">{inviteNote}</p> : null}
        </Modal>
      ) : null}

      {toolKey ? (
        <Modal
          title="API key for tools"
          onClose={() => setToolKey(null)}
          footer={
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setToolKey(null)}
            >
              Done
            </button>
          }
        >
          <p className="muted small">
            Shown once. Paste it into tools such as the VS Code plugin. It acts
            as this person when it calls the chat endpoint.
          </p>
          <div className="invite-link" data-testid="tool-key">
            <input
              type="text"
              readOnly
              value={toolKey.key}
              aria-label="API key for tools"
              onFocus={(event) => event.target.select()}
            />
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void copy(toolKey.key)}
            >
              {copiedText === toolKey.key ? 'Copied' : 'Copy'}
            </button>
            <span className="sr-only" role="status" aria-live="polite">
              {copiedText === toolKey.key ? 'Link copied' : ''}
            </span>
          </div>
          {copyNote(toolKey.key)}
        </Modal>
      ) : null}

      {exporting ? (
        <ExportRecordsModal
          person={exporting}
          onClose={() => setExporting(null)}
          onDone={setRecordsNote}
        />
      ) : null}

      {deletingChats ? (
        <DeleteChatsModal
          person={deletingChats}
          onClose={() => setDeletingChats(null)}
          onDone={(note) => {
            setRecordsNote(note)
            reload()
          }}
        />
      ) : null}
    </section>
  )
}
