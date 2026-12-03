import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import { when } from './format'
import { Drawer, Empty, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'
import type { Person, ToolKey } from './types'

/** Plain words for who someone is: staff role first, then person kind. */
function roleLabel(person: Person): string {
  if (person.role === 'staff') {
    return person.staff_role === 'admin' ? 'Admin' : 'Staff'
  }
  if (person.role === 'patron') return 'Member'
  return 'Guest'
}

function AddPersonDrawer({
  onClose,
  onAdded,
}: {
  onClose: () => void
  onAdded: () => void
}) {
  const [name, setName] = useState('')
  const [email, setEmail] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const emailValid = /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email.trim())
  const valid = name.trim() !== '' && emailValid

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      await api.createPerson(name.trim(), email.trim())
      onAdded()
      onClose()
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not add this person')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Drawer
      title="Add a person"
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="person-form"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Adding…' : 'Add person'}
          </button>
        </>
      }
    >
      <form id="person-form" className="stack" onSubmit={(event) => void submit(event)}>
        <div className="field">
          <label htmlFor="person-name">
            Name<span className="required">*</span>
          </label>
          <input
            id="person-name"
            type="text"
            value={name}
            onChange={(event) => setName(event.target.value)}
          />
        </div>
        <div className="field">
          <label htmlFor="person-email">
            Email<span className="required">*</span>
          </label>
          <input
            id="person-email"
            type="email"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            aria-invalid={email !== '' && !emailValid ? 'true' : undefined}
          />
          {email !== '' && !emailValid ? (
            <span className="field-error">Enter a valid email address.</span>
          ) : null}
        </div>
        <p className="muted small">
          This adds a member. Members do not sign in here; they use the chat
          page. You can make them a chat key once they are listed.
        </p>
        {error ? <p className="form-error">{error}</p> : null}
      </form>
    </Drawer>
  )
}

export function People() {
  const load = useCallback(() => api.people(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [busyId, setBusyId] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)
  const [adding, setAdding] = useState(false)
  const [toolKey, setToolKey] = useState<ToolKey | null>(null)
  const [copied, setCopied] = useState(false)

  async function issueKey(person: Person) {
    setBusyId(person.id)
    setActionError(null)
    try {
      await api.createKey(person.id)
      reload()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not make a key')
    } finally {
      setBusyId(null)
    }
  }

  async function issueToolKey(person: Person) {
    setBusyId(person.id)
    setActionError(null)
    try {
      setCopied(false)
      setToolKey(await api.createToolKey(person.id))
      reload()
    } catch (cause) {
      setActionError(
        cause instanceof Error ? cause.message : 'Could not make a tool key',
      )
    } finally {
      setBusyId(null)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="People & keys"
        intro="Everyone with a chat key. Keys are never shown after they are made."
        actions={
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => setAdding(true)}
          >
            Add person
          </button>
        }
      />
      {error ? <p className="error-text">{error}</p> : null}
      {actionError ? <p className="error-text">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No people yet.">
              People appear here once they join.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="people-table">
                <thead>
                  <tr>
                    <th>Name</th>
                    <th>Email</th>
                    <th>Role</th>
                    <th>Key</th>
                    <th>Key made</th>
                    <th>Tool key</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {data.map((person) => (
                    <tr key={person.id}>
                      <td>{person.display_name}</td>
                      <td>{person.email ?? '—'}</td>
                      <td>{roleLabel(person)}</td>
                      <td>
                        {person.has_active_key ? (
                          <Pill tone="ready">Key ready</Pill>
                        ) : (
                          <Pill tone="off">No key</Pill>
                        )}
                      </td>
                      <td>{when(person.key_created_at)}</td>
                      <td>
                        {person.has_tool_key ? (
                          <Pill tone="ready">Tool key</Pill>
                        ) : (
                          <Pill tone="off">None</Pill>
                        )}
                      </td>
                      <td className="actions">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busyId === person.id}
                          onClick={() => void issueKey(person)}
                        >
                          {busyId === person.id
                            ? 'Making…'
                            : person.has_active_key
                              ? 'Make a new key'
                              : 'Make key'}
                        </button>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busyId === person.id}
                          onClick={() => void issueToolKey(person)}
                        >
                          {person.has_tool_key
                            ? 'New tool key'
                            : 'Make API key for tools'}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </div>
      ) : null}

      {adding ? (
        <AddPersonDrawer onClose={() => setAdding(false)} onAdded={reload} />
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
