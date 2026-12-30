import { useCallback, useState } from 'react'
import type { FormEvent } from 'react'
import { api } from './api'
import {
  COOP_MODELS,
  KINDS,
  defaultsForKind,
  draftFrom,
  emptyDraft,
  keyRequiredFor,
  kindInfo,
  providerStatus,
  type Draft,
} from './overflowKinds'
import type {
  OverflowInput,
  OverflowKind,
  OverflowProvider,
  OverflowTestResult,
} from './types'
import { Drawer, Empty, Modal, PageHead, Pill } from './ui'
import { useApiData } from './useApiData'

function typeLabel(kind: OverflowKind): string {
  return kindInfo(kind).label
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
  const key = draft.api_key.trim()
  if (key !== '') input.api_key = key
  return input
}

function looksLikeUrl(value: string): boolean {
  try {
    const url = new URL(value.trim())
    return url.protocol === 'http:' || url.protocol === 'https:'
  } catch {
    return false
  }
}

function plainTestResult(result: OverflowTestResult): string {
  if (result.ok) {
    const count = result.model_count ?? result.models?.length ?? 0
    return count === 1
      ? 'Connected — 1 model available'
      : `Connected — ${count} models available`
  }
  if (result.status === 401 || result.status === 403) {
    return `Could not connect: wrong key (${result.status})`
  }
  if (result.status) {
    return `Could not connect: the server answered ${result.status}`
  }
  return 'Could not connect: the address did not answer'
}

function ProviderPanel({
  provider,
  onClose,
  onSaved,
  onTested,
}: {
  provider: OverflowProvider | null
  onClose: () => void
  onSaved: () => void
  onTested: (id: string, result: OverflowTestResult) => void
}) {
  const [draft, setDraft] = useState<Draft>(() =>
    provider ? draftFrom(provider) : emptyDraft('coop'),
  )
  const [replaceKey, setReplaceKey] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [tested, setTested] = useState<OverflowTestResult | null>(null)
  const [testing, setTesting] = useState(false)
  const info = kindInfo(draft.kind)
  // The test uses what is saved, so it waits for the changes to be saved.
  const unsaved =
    provider !== null && JSON.stringify(draft) !== JSON.stringify(draftFrom(provider))
  const hasStoredKey = provider?.key_set ?? false
  const showKeyField = !hasStoredKey || replaceKey
  const keyPresent =
    hasStoredKey || draft.api_key.trim() !== ''
  const keyMissing =
    draft.enabled && keyRequiredFor(draft.kind) && !keyPresent

  const valid =
    draft.label.trim() !== '' &&
    looksLikeUrl(draft.base_url) &&
    draft.model.trim() !== '' &&
    (draft.kind !== 'azure_openai' || draft.api_version.trim() !== '') &&
    !keyMissing

  function patch(next: Partial<Draft>) {
    setDraft((current) => ({ ...current, ...next }))
  }

  function changeKind(kind: OverflowKind) {
    setTested(null)
    setDraft((current) => ({
      ...current,
      kind,
      api_key: '',
      ...defaultsForKind(kind),
    }))
  }

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (!valid || busy) return
    setBusy(true)
    setError(null)
    try {
      if (provider) {
        await api.updateOverflowProvider(provider.id, inputFrom(draft))
      } else {
        await api.createOverflowProvider(inputFrom(draft))
      }
      onSaved()
      onClose()
    } catch (cause) {
      // Stay open and keep everything the person typed.
      setError(cause instanceof Error ? cause.message : 'Could not save')
    } finally {
      setBusy(false)
    }
  }

  async function test() {
    if (!provider) return
    setTesting(true)
    setError(null)
    try {
      const result = await api.testOverflowProvider(provider.id)
      setTested(result)
      onTested(provider.id, result)
      if (
        result.ok &&
        result.models &&
        result.models.length > 0 &&
        draft.model.trim() === ''
      ) {
        patch({ model: result.models[0] })
      }
    } catch (cause) {
      const failure: OverflowTestResult = {
        ok: false,
        error: cause instanceof Error ? cause.message : 'Test failed',
      }
      setTested(failure)
      onTested(provider.id, failure)
    } finally {
      setTesting(false)
    }
  }

  // Keep the model that is already chosen (saved or typed) selectable even
  // when the server's list does not mention it, so a test never clears it.
  const testedModels = tested?.models ?? []
  const chosenModel = draft.model.trim()
  const modelOptions =
    chosenModel !== '' && !testedModels.includes(chosenModel)
      ? [chosenModel, ...testedModels]
      : testedModels

  // The Co-op preset already fills these in, so they sit under Advanced.
  const connectionFields = (
    <>
      <div className="field">
        <label htmlFor="provider-base-url">
          Address<span className="required">*</span>
        </label>
        <input
          id="provider-base-url"
          type="text"
          value={draft.base_url}
          onChange={(event) => patch({ base_url: event.target.value })}
          placeholder={
            draft.kind === 'ollama'
              ? 'http://127.0.0.1:11434'
              : draft.kind === 'azure_openai'
                ? 'https://your-resource.openai.azure.com'
                : 'https://…/v1'
          }
          aria-invalid={
            draft.base_url !== '' && !looksLikeUrl(draft.base_url)
              ? 'true'
              : undefined
          }
          aria-describedby={
            draft.base_url !== '' && !looksLikeUrl(draft.base_url)
              ? 'provider-base-url-error'
              : undefined
          }
        />
        {draft.base_url !== '' && !looksLikeUrl(draft.base_url) ? (
          <span id="provider-base-url-error" className="field-error">
            Start the address with http:// or https://.
          </span>
        ) : null}
      </div>

      <div className="field">
        <label htmlFor="provider-model">
          {info.modelLabel}
          <span className="required">*</span>
        </label>
        {draft.kind === 'coop' ? (
          <select
            id="provider-model"
            value={draft.model}
            onChange={(event) => patch({ model: event.target.value })}
          >
            {COOP_MODELS.map((model) => (
              <option key={model} value={model}>
                {model}
              </option>
            ))}
          </select>
        ) : modelOptions.length > 0 ? (
          <select
            id="provider-model"
            value={draft.model}
            onChange={(event) => patch({ model: event.target.value })}
          >
            <option value="">Choose a model…</option>
            {modelOptions.map((model) => (
              <option key={model} value={model}>
                {model}
              </option>
            ))}
          </select>
        ) : (
          <input
            id="provider-model"
            type="text"
            value={draft.model}
            onChange={(event) => patch({ model: event.target.value })}
            placeholder={
              draft.kind === 'azure_openai' ? 'e.g. gpt-4o-mini' : 'e.g. llama3.2'
            }
          />
        )}
        {draft.kind === 'ollama' && modelOptions.length === 0 ? (
          <span className="field-help">
            Save and test to choose from the models the server offers.
          </span>
        ) : null}
      </div>
    </>
  )

  return (
    <Drawer
      title={provider ? `Edit ${provider.label}` : 'Add a backup service'}
      onClose={onClose}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onClose}>
            Cancel
          </button>
          <button
            type="submit"
            form="provider-form"
            className="btn btn-primary"
            disabled={busy || !valid}
          >
            {busy ? 'Saving…' : 'Save'}
          </button>
        </>
      }
    >
      <form id="provider-form" className="stack" onSubmit={(event) => void submit(event)}>
        <div className="field">
          <label htmlFor="provider-kind">Type</label>
          <select
            id="provider-kind"
            value={draft.kind}
            onChange={(event) => changeKind(event.target.value as OverflowKind)}
          >
            {KINDS.map((entry) => (
              <option key={entry.value} value={entry.value}>
                {entry.label}
              </option>
            ))}
          </select>
          <span className="field-help">{info.help}</span>
        </div>

        <div className="field">
          <label htmlFor="provider-label">
            Name<span className="required">*</span>
          </label>
          <input
            id="provider-label"
            type="text"
            value={draft.label}
            onChange={(event) => patch({ label: event.target.value })}
            placeholder="e.g. Inference Co-op"
          />
        </div>

        {draft.kind === 'coop' ? (
          <details className="details">
            <summary>Advanced</summary>
            {connectionFields}
          </details>
        ) : (
          connectionFields
        )}

        {draft.kind === 'azure_openai' ? (
          <div className="field">
            <label htmlFor="provider-api-version">
              API version<span className="required">*</span>
            </label>
            <input
              id="provider-api-version"
              type="text"
              value={draft.api_version}
              onChange={(event) => patch({ api_version: event.target.value })}
              placeholder="2024-10-21"
            />
          </div>
        ) : null}

        <div className="field">
          {showKeyField ? (
            <>
              <label htmlFor="provider-key">
                API key
                {keyRequiredFor(draft.kind) ? (
                  <span className="required">*</span>
                ) : (
                  ' (optional)'
                )}
              </label>
              <input
                id="provider-key"
                data-testid="provider-key"
                className="secret-input"
                type="text"
                name="providerApiKey"
                autoComplete="off"
                autoCapitalize="off"
                autoCorrect="off"
                spellCheck={false}
                data-1p-ignore
                data-lpignore="true"
                value={draft.api_key}
                onChange={(event) => patch({ api_key: event.target.value })}
                placeholder={
                  hasStoredKey
                    ? 'Paste the new key'
                    : keyRequiredFor(draft.kind)
                      ? 'Paste the API key'
                      : 'Only if the server needs one'
                }
              />
              <span className="field-help">
                The secret code the service gave you. It is never shown again
                after saving.
              </span>
            </>
          ) : (
            <div className="field">
              <span className="field-help" data-testid="key-saved">
                Key saved ••••{provider?.key_last4 ?? '????'}
              </span>
              <button
                type="button"
                className="btn-link"
                onClick={() => setReplaceKey(true)}
              >
                Replace key
              </button>
            </div>
          )}
          {keyMissing ? (
            <span className="field-error">
              Add a key before turning this provider on, or turn it off.
            </span>
          ) : null}
        </div>

        <div className="switch-row">
          <input
            id="provider-enabled"
            type="checkbox"
            role="switch"
            checked={draft.enabled}
            onChange={(event) => patch({ enabled: event.target.checked })}
          />
          <label className="switch-text" htmlFor="provider-enabled">
            <strong>Enabled</strong>
            <span>Use this service when the computers here cannot answer.</span>
          </label>
        </div>

        <div className="field">
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void test()}
            disabled={!provider || testing || unsaved}
          >
            {testing ? 'Testing…' : 'Test connection'}
          </button>
          {!provider ? (
            <span className="field-help">
              Save this provider first, then test it here.
            </span>
          ) : null}
          {unsaved ? (
            <span className="field-help">Save your changes first, then test.</span>
          ) : null}
          {tested && !unsaved ? (
            <span
              className={tested.ok ? 'muted small' : 'error-text'}
              data-testid="provider-test-result"
              role="status"
            >
              {plainTestResult(tested)}
            </span>
          ) : null}
        </div>

        {error ? <p className="form-error" role="alert">{error}</p> : null}
      </form>
    </Drawer>
  )
}

export function Providers() {
  const load = useCallback(() => api.overflowProviders(), [])
  const { data, error, loading, reload } = useApiData(load)
  const settingsLoad = useCallback(() => api.orgSettings(), [])
  const settings = useApiData(settingsLoad)
  const localOnly = settings.data?.local_only === true
  const [panel, setPanel] = useState<{ open: boolean; provider: OverflowProvider | null }>(
    { open: false, provider: null },
  )
  const [results, setResults] = useState<Record<string, OverflowTestResult>>({})
  const [pendingDelete, setPendingDelete] = useState<OverflowProvider | null>(null)
  const [busy, setBusy] = useState(false)
  const [deleteError, setDeleteError] = useState<string | null>(null)
  const [actionError, setActionError] = useState<string | null>(null)

  const refresh = useCallback(() => reload(), [reload])

  async function remove(provider: OverflowProvider) {
    setBusy(true)
    setDeleteError(null)
    try {
      await api.deleteOverflowProvider(provider.id)
      setPendingDelete(null)
      refresh()
    } catch (cause) {
      setDeleteError(cause instanceof Error ? cause.message : 'Could not remove')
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
    setActionError(null)
    try {
      await api.orderOverflowProviders(ids)
      refresh()
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : 'Could not reorder')
    } finally {
      setBusy(false)
    }
  }

  return (
    <section className="stack">
      <PageHead
        title="Backup AI services"
        intro="Chats try these in order when the computers here cannot answer. The first ready one wins."
        actions={
          <button
            type="button"
            className="btn btn-primary"
            disabled={localOnly}
            onClick={() => setPanel({ open: true, provider: null })}
          >
            Add a backup service
          </button>
        }
      />
      {localOnly ? (
        <div className="table-card" data-testid="local-only-banner">
          <div className="btn-row" style={{ justifyContent: 'flex-start' }}>
            <Pill tone="ready">Off: local-only mode</Pill>
            <span className="muted small">
              Chats never leave this machine. Backup providers are turned off.
            </span>
          </div>
        </div>
      ) : null}
      {error ? <p className="error-text" role="alert">{error}</p> : null}
      {actionError ? <p className="error-text" role="alert">{actionError}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}

      {data ? (
        <div className="table-card">
          {data.length === 0 ? (
            <Empty title="No backup services yet.">
              Add one so chats keep working when the computers here cannot answer.
            </Empty>
          ) : (
            <div className="table-scroll">
              <table data-testid="providers-table" className="responsive-table">
                <thead>
                  <tr>
                    <th>Order</th>
                    <th>Service</th>
                    <th>Status</th>
                    <th>Key</th>
                    <th>Address</th>
                    <th><span className="sr-only">Actions</span></th>
                  </tr>
                </thead>
                <tbody>
                  {data.map((provider, index) => {
                    const status = providerStatus(
                      provider,
                      results[provider.id]?.ok,
                    )
                    return (
                      <tr
                        key={provider.id}
                        data-testid={`provider-row-${provider.id}`}
                      >
                        <td>
                          <div className="btn-row" style={{ justifyContent: 'flex-start' }}>
                            <span className="muted small">{index + 1}</span>
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              aria-label={`Move ${provider.label} up`}
                              disabled={busy || index === 0}
                              onClick={() => void move(index, -1)}
                            >
                              ↑
                            </button>
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              aria-label={`Move ${provider.label} down`}
                              disabled={busy || index === data.length - 1}
                              onClick={() => void move(index, 1)}
                            >
                              ↓
                            </button>
                          </div>
                        </td>
                        <td>
                          <strong>{provider.label}</strong>
                          <br />
                          <span className="muted small">
                            {typeLabel(provider.kind)}
                          </span>
                        </td>
                        <td>
                          <Pill tone={status.tone}>{status.label}</Pill>
                        </td>
                        <td data-testid={`provider-key-${provider.id}`}>
                          {provider.key_set ? (
                            <span className="small">
                              Key saved ••••{provider.key_last4 ?? '????'}
                            </span>
                          ) : keyRequiredFor(provider.kind) ? (
                            <span className="small muted">No key</span>
                          ) : (
                            <span className="small muted">No key needed</span>
                          )}
                        </td>
                        <td className="small">{provider.base_url}</td>
                        <td className="actions">
                          <div className="btn-row">
                            <button
                              type="button"
                              className="btn btn-secondary btn-sm"
                              onClick={() =>
                                setPanel({ open: true, provider })
                              }
                            >
                              Edit
                            </button>
                            <button
                              type="button"
                              className="btn btn-danger btn-sm"
                              onClick={() => {
                                setDeleteError(null)
                                setPendingDelete(provider)
                              }}
                            >
                              Remove
                            </button>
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

      {panel.open ? (
        <ProviderPanel
          provider={panel.provider}
          onClose={() => setPanel({ open: false, provider: null })}
          onSaved={refresh}
          onTested={(id, result) =>
            setResults((current) => ({ ...current, [id]: result }))
          }
        />
      ) : null}

      {pendingDelete ? (
        <Modal
          title="Remove this provider?"
          onClose={() => setPendingDelete(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setPendingDelete(null)}
              >
                Keep it
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => void remove(pendingDelete)}
              >
                {busy ? 'Removing…' : 'Remove provider'}
              </button>
            </>
          }
        >
          <p>
            Chats will stop using <strong>{pendingDelete.label}</strong> as a
            backup. This cannot be undone.
          </p>
          {deleteError ? (
            <p className="form-error" role="alert">
              {deleteError}
            </p>
          ) : null}
        </Modal>
      ) : null}
    </section>
  )
}
