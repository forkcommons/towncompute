import { useCallback, useState, type FormEvent } from 'react'
import { api } from './api'
import { KINDS, draftFrom, emptyDraft, kindInfo, type Draft } from './overflowKinds'
import type {
  OverflowInput,
  OverflowKind,
  OverflowProvider,
  OverflowTestResult,
} from './types'
import { useApiData } from './useApiData'

interface OverflowFormProps {
  initial: Draft
  editing: OverflowProvider | null
  busy: boolean
  save: (draft: Draft, editing: OverflowProvider | null) => Promise<void>
  cancel?: () => void
}

/** Add/edit form whose fields follow the selected provider type. */
export function OverflowForm({
  initial,
  editing,
  busy,
  save,
  cancel,
}: OverflowFormProps) {
  const [draft, setDraft] = useState(initial)
  const info = kindInfo(draft.kind)

  function patch(next: Partial<Draft>) {
    setDraft((current) => ({ ...current, ...next }))
  }

  async function onSubmit(event: FormEvent) {
    event.preventDefault()
    await save(draft, editing)
  }

  return (
    <form className="overflow-form" onSubmit={(event) => void onSubmit(event)}>
      <h2>{editing ? `Edit ${editing.label}` : 'Add provider'}</h2>

      <label htmlFor="overflow-kind">Type</label>
      <select
        id="overflow-kind"
        value={draft.kind}
        onChange={(event) => patch({ kind: event.target.value as OverflowKind })}
      >
        {KINDS.map((entry) => (
          <option key={entry.value} value={entry.value}>
            {entry.label}
          </option>
        ))}
      </select>
      <p className="muted" data-testid="kind-help">
        {info.help}
      </p>

      <label htmlFor="overflow-label">Name</label>
      <input
        id="overflow-label"
        value={draft.label}
        onChange={(event) => patch({ label: event.target.value })}
        placeholder="e.g. Inference Co-op"
        required
      />

      <label htmlFor="overflow-base-url">Base URL</label>
      <input
        id="overflow-base-url"
        value={draft.base_url}
        onChange={(event) => patch({ base_url: event.target.value })}
        placeholder={
          draft.kind === 'ollama'
            ? 'http://127.0.0.1:11434'
            : draft.kind === 'azure_openai'
              ? 'https://your-resource.openai.azure.com'
              : 'https://…/v1'
        }
        required
      />

      <label htmlFor="overflow-model">{info.modelLabel}</label>
      <input
        id="overflow-model"
        value={draft.model}
        onChange={(event) => patch({ model: event.target.value })}
        required
      />

      {draft.kind === 'azure_openai' ? (
        <>
          <label htmlFor="overflow-api-version">API version</label>
          <input
            id="overflow-api-version"
            value={draft.api_version}
            onChange={(event) => patch({ api_version: event.target.value })}
            placeholder="2024-10-21"
            required
          />
        </>
      ) : null}

      <label htmlFor="overflow-api-key">
        API key{info.keyRequired ? '' : ' (optional)'}
      </label>
      <input
        id="overflow-api-key"
        type="password"
        autoComplete="off"
        value={draft.api_key}
        onChange={(event) => patch({ api_key: event.target.value })}
        placeholder={
          editing?.key_set
            ? 'Leave empty to keep the stored key'
            : info.keyRequired
              ? 'Paste the API key'
              : 'Only if the server needs one'
        }
      />
      <p className="muted" data-testid="form-key-status">
        {editing?.key_set
          ? `Key set (…${editing.key_last4 ?? '????'})`
          : info.keyRequired
            ? 'No key set'
            : 'No key needed'}
      </p>

      <label>
        <input
          type="checkbox"
          checked={draft.enabled}
          onChange={(event) => patch({ enabled: event.target.checked })}
        />{' '}
        Enabled
      </label>

      <div className="actions">
        <button type="submit" disabled={busy}>
          {editing ? 'Save changes' : 'Add provider'}
        </button>
        {cancel ? (
          <button type="button" onClick={cancel} disabled={busy}>
            Cancel
          </button>
        ) : null}
      </div>
    </form>
  )
}

function inputFrom(draft: Draft): OverflowInput {
  const input: OverflowInput = {
    kind: draft.kind,
    label: draft.label.trim(),
    base_url: draft.base_url.trim(),
    model: draft.model.trim(),
    enabled: draft.enabled,
  }
  if (draft.kind === 'azure_openai') {
    input.api_version = draft.api_version.trim()
  }
  if (draft.api_key.trim() !== '') input.api_key = draft.api_key.trim()
  return input
}

export function OverflowProviders() {
  const load = useCallback(() => api.overflowProviders(), [])
  const { data, error, loading, reload } = useApiData(load)
  const [editing, setEditing] = useState<OverflowProvider | null>(null)
  const [formKey, setFormKey] = useState(0)
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState<string | null>(null)
  const [results, setResults] = useState<Record<string, OverflowTestResult>>({})

  const refresh = useCallback(() => {
    setEditing(null)
    setFormKey((key) => key + 1)
    reload()
  }, [reload])

  async function save(draft: Draft, current: OverflowProvider | null) {
    setBusy(true)
    setMessage(null)
    try {
      if (current) {
        await api.updateOverflowProvider(current.id, inputFrom(draft))
        setMessage('Saved.')
      } else {
        await api.createOverflowProvider(inputFrom(draft))
        setMessage('Provider added.')
      }
      refresh()
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  async function toggle(provider: OverflowProvider) {
    setBusy(true)
    setMessage(null)
    try {
      const input: OverflowInput = {
        kind: provider.kind,
        label: provider.label,
        base_url: provider.base_url,
        model: provider.model,
        enabled: !provider.enabled,
      }
      if (provider.api_version) input.api_version = provider.api_version
      await api.updateOverflowProvider(provider.id, input)
      refresh()
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  async function test(provider: OverflowProvider) {
    setBusy(true)
    try {
      const result = await api.testOverflowProvider(provider.id)
      setResults((current) => ({ ...current, [provider.id]: result }))
    } catch (cause) {
      setResults((current) => ({
        ...current,
        [provider.id]: {
          ok: false,
          error: cause instanceof Error ? cause.message : String(cause),
        },
      }))
    } finally {
      setBusy(false)
    }
  }

  async function remove(provider: OverflowProvider) {
    if (!window.confirm(`Delete overflow provider “${provider.label}”?`)) return
    setBusy(true)
    setMessage(null)
    try {
      await api.deleteOverflowProvider(provider.id)
      refresh()
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  async function move(index: number, delta: number) {
    if (!data) return
    const target = index + delta
    if (target < 0 || target >= data.length) return
    const ids = data.map((provider) => provider.id)
    ;[ids[index], ids[target]] = [ids[target], ids[index]]
    setBusy(true)
    try {
      await api.orderOverflowProviders(ids)
      reload()
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  return (
    <section>
      <h1>Settings → Overflow providers</h1>
      <p className="muted">
        When LUCID cannot answer, requests try these providers in order. Co-op
        usage is paid from the key owner&apos;s co-op allowance and credits.
      </p>
      {error ? <p className="error">{error}</p> : null}
      {loading && !data ? <p>Loading…</p> : null}

      {data ? (
        <>
          {data.length === 0 ? (
            <p className="muted">No overflow providers yet.</p>
          ) : (
            <table data-testid="overflow-table">
              <thead>
                <tr>
                  <th>Order</th>
                  <th>Provider</th>
                  <th>Base URL</th>
                  <th>Model</th>
                  <th>Key</th>
                  <th>Enabled</th>
                  <th>Test</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {data.map((provider, index) => {
                  const result = results[provider.id]
                  return (
                    <tr key={provider.id} data-testid={`overflow-row-${provider.id}`}>
                      <td className="order">
                        {index + 1}
                        <button
                          type="button"
                          aria-label={`Move ${provider.label} up`}
                          disabled={busy || index === 0}
                          onClick={() => void move(index, -1)}
                        >
                          ↑
                        </button>
                        <button
                          type="button"
                          aria-label={`Move ${provider.label} down`}
                          disabled={busy || index === data.length - 1}
                          onClick={() => void move(index, 1)}
                        >
                          ↓
                        </button>
                      </td>
                      <td>
                        <strong>{provider.label}</strong>
                        <br />
                        <span className="muted">
                          {kindInfo(provider.kind).label}
                        </span>
                      </td>
                      <td>{provider.base_url}</td>
                      <td>
                        {provider.model}
                        {provider.api_version ? (
                          <>
                            <br />
                            <span className="muted">{provider.api_version}</span>
                          </>
                        ) : null}
                      </td>
                      <td data-testid={`overflow-key-${provider.id}`}>
                        {provider.key_set
                          ? `Key set (…${provider.key_last4 ?? '????'})`
                          : kindInfo(provider.kind).keyRequired
                            ? 'No key set'
                            : 'No key needed'}
                      </td>
                      <td>
                        <input
                          type="checkbox"
                          aria-label={`Enable ${provider.label}`}
                          checked={provider.enabled}
                          disabled={busy}
                          onChange={() => void toggle(provider)}
                        />
                      </td>
                      <td>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void test(provider)}
                        >
                          Test
                        </button>
                        {result ? (
                          <span
                            className={result.ok ? 'muted' : 'error'}
                            data-testid={`overflow-test-${provider.id}`}
                          >
                            {result.ok
                              ? `OK (${result.model_count ?? 0})`
                              : `Failed${result.status ? ` ${result.status}` : ''}`}
                          </span>
                        ) : null}
                      </td>
                      <td className="actions">
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => {
                            setEditing(provider)
                            setFormKey((key) => key + 1)
                          }}
                        >
                          Edit
                        </button>
                        <button
                          type="button"
                          disabled={busy}
                          onClick={() => void remove(provider)}
                        >
                          Delete
                        </button>
                      </td>
                    </tr>
                  )
                })}
              </tbody>
            </table>
          )}

          <OverflowForm
            key={formKey}
            initial={editing ? draftFrom(editing) : emptyDraft()}
            editing={editing}
            busy={busy}
            save={save}
            cancel={
              editing
                ? () => {
                    setEditing(null)
                    setFormKey((key) => key + 1)
                  }
                : undefined
            }
          />
        </>
      ) : null}

      {message ? <p className="muted">{message}</p> : null}
    </section>
  )
}
