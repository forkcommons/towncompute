import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import { when } from './format'
import { Drawer, Empty, Modal, PageHead, Pill, type Tone } from './ui'
import { useApiData } from './useApiData'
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

function InviteMemberDrawer({
  emailConfigured,
  onClose,
  onInvited,
}: {
  emailConfigured: boolean
  onClose: () => void
  onInvited: (invite: MemberInvite) => void
}) {
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [alsoEmail, setAlsoEmail] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())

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
            disabled={busy || !emailValid}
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
          />
          {email !== '' && !emailValid ? (
            <span className="field-error">Enter a valid email address.</span>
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
        {error ? <p className="form-error">{error}</p> : null}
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
        Remove {person.display_name}? They can no longer sign in. Their usage
        history is kept.
      </p>
      {error ? <p className="form-error">{error}</p> : null}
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
        Keys are for tools such as the VS Code plugin. They act as the person
        when they call the chat endpoint. Keys are never shown after they are
        made.
      </p>
      {error ? <p className="error-text">{error}</p> : null}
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
  const emailStatus = useApiData(useCallback(() => api.emailStatus(), []))
  const emailConfigured = emailStatus.data?.configured ?? false
  const invitesLoad = useCallback(() => api.pendingInvites(), [])
  const invites = useApiData(invitesLoad)
  const [resent, setResent] = useState<ResentInvite | null>(null)
  const [canceling, setCanceling] = useState<PendingInvite | null>(null)
  const [cancelBusy, setCancelBusy] = useState(false)
  const [inviteBusy, setInviteBusy] = useState<string | null>(null)

  const [busyId, setBusyId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [inviting, setInviting] = useState(false)
  const [memberInvite, setMemberInvite] = useState<MemberInvite | null>(null)
  const [removing, setRemoving] = useState<Person | null>(null)
  const [removeBusy, setRemoveBusy] = useState(false)
  const [removeError, setRemoveError] = useState<string | null>(null)
  const [toolKey, setToolKey] = useState<ToolKey | null>(null)
  const [copied, setCopied] = useState(false)
  const [inviteCopied, setInviteCopied] = useState(false)
  const [emailing, setEmailing] = useState(false)
  const [inviteNote, setInviteNote] = useState<string | null>(null)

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
    setInviteNote(null)
    try {
      await api.cancelInvite(canceling.id)
      setCanceling(null)
      invites.reload()
    } catch (cause) {
      setInviteNote(
        cause instanceof Error ? cause.message : 'The invite could not be cancelled',
      )
    } finally {
      setCancelBusy(false)
    }
  }

  const inviteLink = memberInvite
    ? `${window.location.origin}/accept-member-invite/${memberInvite.token}`
    : ''
  const resentLink = resent
    ? `${window.location.origin}/accept-member-invite/${resent.token}`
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
      {error ? <p className="error-text">{error}</p> : null}
      {actionError ? <p className="error-text">{actionError}</p> : null}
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
            <table data-testid="waiting-table">
              <thead>
                <tr>
                  <th>Name</th>
                  <th>Email</th>
                  <th>Sent</th>
                  <th>Expires</th>
                  <th>Emailed</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {invites.data.map((invite) => (
                  <tr key={invite.id}>
                    <td>{invite.display_name ?? '—'}</td>
                    <td>{invite.email}</td>
                    <td>{when(invite.sent_at)}</td>
                    <td>{when(invite.expires_at)}</td>
                    <td>{invite.emailed ? 'Yes' : 'No'}</td>
                    <td className="actions">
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
              <table data-testid="people-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Email</th>
                    <th>Status</th>
                    <th>Last used</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {data.map((person) => (
                    <tr key={person.id}>
                      <td>
                        {person.display_name}
                        <span className="muted small"> · {roleLabel(person)}</span>
                      </td>
                      <td>{person.email ?? '—'}</td>
                      <td>
                        <StatusChip status={person.status} />
                      </td>
                      <td>{when(person.last_used)}</td>
                      <td className="actions">
                        {person.role === 'member' ? (
                          <details className="row-menu">
                            <summary className="btn btn-secondary btn-sm">
                              Actions
                            </summary>
                            <div className="row-menu-list">
                              {person.status === 'active' ? (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-sm"
                                  disabled={busyId === person.id}
                                  onClick={() => void changeStatus(person, 'suspend')}
                                >
                                  Pause
                                </button>
                              ) : null}
                              {person.status === 'suspended' ? (
                                <button
                                  type="button"
                                  className="btn btn-secondary btn-sm"
                                  disabled={busyId === person.id}
                                  onClick={() => void changeStatus(person, 'restore')}
                                >
                                  Restore
                                </button>
                              ) : null}
                              {person.status !== 'removed' ? (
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
              onClick={() => {
                void navigator.clipboard
                  .writeText(resentLink)
                  .catch(() => undefined)
              }}
            >
              Copy
            </button>
          </div>
        </Modal>
      ) : null}

      {inviting ? (
        <InviteMemberDrawer
          emailConfigured={emailConfigured}
          onClose={() => setInviting(false)}
          onInvited={(invite) => {
            setInviteCopied(false)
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
              onClick={() => {
                void navigator.clipboard
                  .writeText(inviteLink)
                  .then(() => setInviteCopied(true))
                  .catch(() => setInviteCopied(false))
              }}
            >
              {inviteCopied ? 'Copied' : 'Copy'}
            </button>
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
              onClick={() => {
                setCopied(false)
                void navigator.clipboard
                  .writeText(toolKey.key)
                  .then(() => setCopied(true))
                  .catch(() => setCopied(false))
              }}
            >
              {copied ? 'Copied' : 'Copy'}
            </button>
          </div>
        </Modal>
      ) : null}
    </section>
  )
}
