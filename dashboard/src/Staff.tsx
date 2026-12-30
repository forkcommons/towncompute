import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import { when } from './format'
import { lockedUntil } from './securityHelpers'
import { Drawer, Empty, LoadError, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { StaffInvite, StaffMember } from './types'
import { copyText } from './clipboard'

function inviteLink(base: string, token: string): string {
  return `${base}/accept-invite/${token}`
}

function roleLabel(role: StaffMember['staff_role']): string {
  return role === 'admin' ? 'Admin' : 'Staff'
}

function InviteStaffDrawer({
  emailConfigured,
  existingEmails,
  onClose,
  onInvited,
}: {
  emailConfigured: boolean
  existingEmails: string[]
  onClose: () => void
  onInvited: (invite: StaffInvite) => void
}) {
  const [email, setEmail] = useState('')
  const [role, setRole] = useState<'staff' | 'admin'>('staff')
  const [alsoEmail, setAlsoEmail] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const valid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const existingPerson =
    valid && existingEmails.includes(email.trim().toLowerCase())

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid) return
    setBusy(true)
    setError(null)
    try {
      const invite = await api.inviteStaff(
        email.trim(),
        role,
        alsoEmail && emailConfigured,
      )
      onInvited(invite)
      onClose()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not make an invite')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Invite a staff member"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="invite-form"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Making link…' : 'Make invite link'}
          </button>
        </>
      }
    >
      <form id="invite-form" className="stack" onSubmit={(event) => void submit(event)}>
        {existingPerson ? (
          <p className="notice notice-warn" role="alert">
            This resets the person&apos;s password. Their saved staff chats, and
            any chat that is not locked, will be deleted. Locked chats from
            before they joined the staff stay. A member needs their backup code
            to open them. A guest without a backup code must open this link in
            the same browser they chat in: only that browser can open their
            chats.
          </p>
        ) : null}
        <div className="field">
          <label htmlFor="invite-email">
            Email<span className="required">*</span>
          </label>
          <input
            id="invite-email"
            type="email"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            aria-invalid={
              email !== '' && !valid ? 'true' : undefined
            }
            aria-describedby={
              email !== '' && !valid ? 'invite-email-error' : undefined
            }
          />
          {email !== '' && !valid ? (
            <span id="invite-email-error" className="field-error">
              Enter a valid email address.
            </span>
          ) : null}
        </div>
        <div className="field">
          <label htmlFor="invite-role">Role</label>
          <select
            id="invite-role"
            value={role}
            onChange={(event) =>
              setRole(event.target.value === 'admin' ? 'admin' : 'staff')
            }
          >
            <option value="staff">Staff</option>
            <option value="admin">Admin</option>
          </select>
          <span className="field-help">
            Admins can invite people, reset passwords and manage providers.
          </span>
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
            Email is not set up. You will get a one-time link to share yourself.
            It is valid for 7 days.
          </p>
        )}
        {error ? <p className="form-error" role="alert">{error}</p> : null}
      </form>
    </Drawer>
  )
}

export function Staff() {
  const load = useCallback(() => api.staff(), [])
  const { data, error, loading, reload } = useApiData(load)
  const allPeople = useApiData(useCallback(() => api.people(true), []))
  const emailStatus = useApiData(useCallback(() => api.emailStatus(), []))
  const emailConfigured = emailStatus.data?.configured ?? false
  const shareBase = useApiData(useCallback(() => api.shareBase(), []))
  const base = shareBase.data?.base ?? window.location.origin
  const noAddress = shareBase.data ? !shareBase.data.has_address : false
  const { me } = useAuth()
  // Who has a sign-in an invite would reset. A paused person is refused by the
  // hub, and a removed one gets a new, empty account: nothing is reset for them.
  const existingEmails = (allPeople.data ?? [])
    .filter((person) => person.status !== 'suspended' && person.status !== 'removed')
    .map((person) => (person.email ?? '').trim().toLowerCase())
    .filter((email) => email !== '')
  const [inviting, setInviting] = useState(false)
  const [invite, setInvite] = useState<{ invite: StaffInvite; reset: boolean } | null>(
    null,
  )
  const [pendingReset, setPendingReset] = useState<StaffMember | null>(null)
  const [copied, setCopied] = useState(false)
  const [copyFailed, setCopyFailed] = useState(false)
  const [pendingRemove, setPendingRemove] = useState<StaffMember | null>(null)
  const [pendingTwoStep, setPendingTwoStep] = useState<StaffMember | null>(null)
  const [busy, setBusy] = useState(false)
  const [removeError, setRemoveError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [actionNote, setActionNote] = useState<string | null>(null)

  async function resetTwoStep(member: StaffMember) {
    setActionError(null)
    setActionNote(null)
    setBusy(true)
    try {
      await api.resetStaffTwoStep(member.id)
      setPendingTwoStep(null)
      setActionNote(
        `Two-step sign-in is off for ${member.display_name}. They will be asked to set it up again if your organization requires it.`,
      )
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not reset two-step sign-in')
    } finally {
      setBusy(false)
    }
  }

  async function unlock(member: StaffMember) {
    setActionError(null)
    setActionNote(null)
    try {
      await api.unlockStaff(member.id)
      setActionNote(`${member.display_name} can sign in again.`)
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not unlock')
    }
  }

  async function resetPassword(member: StaffMember) {
    setActionError(null)
    try {
      const created = await api.resetStaff(member.id)
      setPendingReset(null)
      setCopied(false)
      setCopyFailed(false)
      setInvite({ invite: created, reset: true })
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not reset')
    }
  }

  async function remove(member: StaffMember) {
    setBusy(true)
    setRemoveError(null)
    try {
      await api.removeStaff(member.id)
      setPendingRemove(null)
      reload()
    } catch (cause) {
      setRemoveError(cause instanceof Error ? cause.message : 'Could not remove')
    } finally {
      setBusy(false)
    }
  }

  async function copyLink() {
    if (!invite) return
    const done = await copyText(inviteLink(base, invite.invite.token))
    setCopied(done)
    setCopyFailed(!done)
  }

  return (
    <section className="stack">
      <PageHead
        title="Staff"
        intro="People who can sign in to this dashboard."
        actions={
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setInviting(true)}
          >
            Invite staff
          </button>
        }
      />
      {error ? <LoadError message={error} onRetry={reload} /> : null}
      {actionError ? <p className="error-text" role="alert">{actionError}</p> : null}
      {actionNote ? (
        <p className="small" role="status">
          {actionNote}
        </p>
      ) : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No staff yet.">
              Invite someone to help run TownCompute.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="staff-table" className="responsive-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Email</th>
                    <th>Role</th>
                    <th>Two-step</th>
                    <th>Last sign-in</th>
                    <th><span className="sr-only">Actions</span></th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((member) => {
                    const self = member.id === me?.id
                    return (
                      <tr key={member.id}>
                        <td data-label="Name">
                          {member.display_name}
                          {self ? (
                            <span className="muted small"> (you)</span>
                          ) : null}
                        </td>
                        <td data-label="Email">{member.email ?? '—'}</td>
                        <td data-label="Role">
                          <Pill tone={member.staff_role === 'admin' ? 'ready' : 'off'}>
                            {roleLabel(member.staff_role)}
                          </Pill>
                        </td>
                        <td data-label="Two-step">
                          <Pill tone={member.two_step_enabled ? 'ready' : 'off'}>
                            {member.two_step_enabled ? 'On' : 'Off'}
                          </Pill>
                          {member.locked_until ? (
                            <p className="small" data-testid="staff-locked">
                              Locked until {lockedUntil(member.locked_until)}
                            </p>
                          ) : null}
                        </td>
                        <td data-label="Last sign-in">{when(member.last_sign_in)}</td>
                        <td className="actions" data-label="Actions">
                          <div className="btn-row">
                            {member.locked_until ? (
                              <button
                                type="button"
                                className="btn btn-secondary btn-sm"
                                onClick={() => void unlock(member)}
                              >
                                Unlock
                              </button>
                            ) : null}
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              onClick={() => setPendingReset(member)}
                            >
                              Reset password
                            </button>
                            {member.two_step_enabled ? (
                              <button
                                type="button"
                                className="btn btn-secondary btn-sm"
                                onClick={() => setPendingTwoStep(member)}
                              >
                                Reset two-step
                              </button>
                            ) : null}
                            {self ? null : (
                              <button
                                type="button"
                                className="btn btn-danger btn-sm"
                                onClick={() => {
                                  setRemoveError(null)
                                  setPendingRemove(member)
                                }}
                              >
                                Remove
                              </button>
                            )}
                          </div>
                        </td>
                      </tr>
                    )
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}

      {inviting ? (
        <InviteStaffDrawer
          emailConfigured={emailConfigured}
          existingEmails={existingEmails}
          onClose={() => setInviting(false)}
          onInvited={(created) => {
            setCopied(false)
      setCopyFailed(false)
            setInvite({ invite: created, reset: false })
          }}
        />
      ) : null}

      {pendingReset ? (
        <Modal
          title="Reset this person's password?"
          onClose={() => setPendingReset(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPendingReset(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void resetPassword(pendingReset)}
              >
                Make reset link
              </button>
            </>
          }
        >
          <p role="alert">
            This resets the person&apos;s password. Their saved staff chats, and
            any chat that is not locked, will be deleted. Locked chats from
            before they joined the staff stay. A member needs their backup code
            to open them. A guest without a backup code must open this link in
            the same browser they chat in: only that browser can open their
            chats.
          </p>
        </Modal>
      ) : null}

      {invite ? (
        <Modal
          title={invite.reset ? 'Password reset link' : 'Invite link'}
          onClose={() => setInvite(null)}
          footer={
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => setInvite(null)}
            >
              Done
            </button>
          }
        >
          <p className="muted small">
            {invite.reset
              ? `Share this one-time link with ${invite.invite.email} so they can choose a new password.`
              : `Share this one-time link with ${invite.invite.email}.`}{' '}
            It expires {when(invite.invite.expires_at)} and works once.
          </p>
          {noAddress ? (
            <p className="notice notice-warn" role="alert">
              Set the address first, or this link only works on this computer.
            </p>
          ) : null}
          <div className="invite-link" data-testid="invite-link">
            <input
              type="text"
              readOnly
              value={inviteLink(base, invite.invite.token)}
              aria-label="Invite link"
              onFocus={(event) => event.target.select()}
            />
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => void copyLink()}
            >
              {copied ? 'Copied' : 'Copy'}
            </button>
            <span className="sr-only" role="status" aria-live="polite">
              {copied ? 'Link copied' : ''}
            </span>
            {copyFailed ? (
              <p className="form-error" role="alert">Could not copy. Select the link and copy it yourself.</p>
            ) : null}
          </div>
        </Modal>
      ) : null}

      {pendingRemove ? (
        <Modal
          title="Remove this staff member?"
          onClose={() => setPendingRemove(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPendingRemove(null)}
              >
                Keep them
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => void remove(pendingRemove)}
              >
                {busy ? 'Removing…' : 'Remove staff member'}
              </button>
            </>
          }
        >
          <p>
            <strong>{pendingRemove.display_name}</strong> will be signed out and
            will not be able to sign in again. Their chats and usage records are
            kept; your Records rule still deletes old chats. Invite links and guest
            codes they made and nobody used yet stop working. You can invite the
            same email address again, which makes a new, empty account; the old
            chats do not come back. You cannot
            remove yourself or the last admin.
          </p>
          {removeError ? (
            <p className="form-error" role="alert">
              {removeError}
            </p>
          ) : null}
        </Modal>
      ) : null}

      {pendingTwoStep ? (
        <Modal
          title="Turn off two-step sign-in?"
          onClose={() => setPendingTwoStep(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPendingTwoStep(null)}
              >
                Keep two-step on
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => void resetTwoStep(pendingTwoStep)}
              >
                {busy ? 'Turning off…' : 'Turn off two-step'}
              </button>
            </>
          }
        >
          <p>
            This removes the second sign-in step for{' '}
            <strong>{pendingTwoStep.display_name}</strong>. Their password alone
            will be enough to sign in until they set it up again.
          </p>
        </Modal>
      ) : null}
    </section>
  )
}
