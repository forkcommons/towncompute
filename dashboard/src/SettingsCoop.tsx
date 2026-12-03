import { useCallback, useState, type FormEvent } from 'react'
import { api } from './api'
import type { CoopSettings, CoopTestResult, CoopUpdate } from './types'
import { useApiData } from './useApiData'

interface CoopFormProps {
  settings: CoopSettings
  save: (update: CoopUpdate) => Promise<CoopSettings>
  test: () => Promise<CoopTestResult>
}

const MODEL_SUGGESTIONS = [
  'deepseek-flash-green',
  'glm-flash-green',
  'deepseek-flash-tee',
  'glm-tee',
]

export function CoopForm({ settings, save, test }: CoopFormProps) {
  const [stored, setStored] = useState(settings)
  const [baseUrl, setBaseUrl] = useState(settings.base_url)
  const [model, setModel] = useState(settings.model)
  const [enabled, setEnabled] = useState(settings.enabled)
  const [apiKey, setApiKey] = useState('')
  const [busy, setBusy] = useState(false)
  const [message, setMessage] = useState<string | null>(null)
  const [testResult, setTestResult] = useState<CoopTestResult | null>(null)

  async function onSubmit(event: FormEvent) {
    event.preventDefault()
    setBusy(true)
    setMessage(null)
    try {
      const update: CoopUpdate = { base_url: baseUrl, model, enabled }
      // An empty field keeps the key already stored; the field never echoes it.
      if (apiKey.trim() !== '') update.api_key = apiKey.trim()
      const saved = await save(update)
      setStored(saved)
      setApiKey('')
      setMessage('Saved.')
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  async function onTest() {
    setBusy(true)
    setMessage(null)
    try {
      setTestResult(await test())
    } catch (cause) {
      setTestResult({
        ok: false,
        error: cause instanceof Error ? cause.message : String(cause),
      })
    } finally {
      setBusy(false)
    }
  }

  return (
    <form onSubmit={(event) => void onSubmit(event)}>
      <p className="muted">
        Requests go to the Inference Co-op only when LUCID cannot answer. Co-op
        usage is paid from the key owner&apos;s co-op allowance and credits.
      </p>

      <label htmlFor="coop-base-url">Base URL</label>
      <input
        id="coop-base-url"
        value={baseUrl}
        onChange={(event) => setBaseUrl(event.target.value)}
        required
      />

      <label htmlFor="coop-model">Model</label>
      <input
        id="coop-model"
        list="coop-model-options"
        value={model}
        onChange={(event) => setModel(event.target.value)}
        required
      />
      <datalist id="coop-model-options">
        {MODEL_SUGGESTIONS.map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>

      <label htmlFor="coop-api-key">API key</label>
      <input
        id="coop-api-key"
        type="password"
        autoComplete="off"
        placeholder={
          stored.key_set
            ? 'Leave empty to keep the stored key'
            : 'Paste the co-op member key'
        }
        value={apiKey}
        onChange={(event) => setApiKey(event.target.value)}
      />
      <p className="muted" data-testid="coop-key-status">
        {stored.key_set
          ? `Key set (…${stored.key_last4 ?? '????'})`
          : 'No key set'}
      </p>

      <label>
        <input
          type="checkbox"
          checked={enabled}
          onChange={(event) => setEnabled(event.target.checked)}
        />{' '}
        Enabled
      </label>

      <div className="actions">
        <button type="submit" disabled={busy}>
          Save
        </button>
        <button type="button" onClick={() => void onTest()} disabled={busy}>
          Test connection
        </button>
      </div>

      {message ? <p className="muted">{message}</p> : null}
      {testResult ? (
        <p
          className={testResult.ok ? 'muted' : 'error'}
          data-testid="coop-test-result"
        >
          {testResult.ok
            ? `Connection OK: ${testResult.model_count ?? 0} models`
            : `Connection failed: ${testResult.status ?? 'no response'}${
                testResult.error ? ` — ${testResult.error}` : ''
              }`}
        </p>
      ) : null}
    </form>
  )
}

export function SettingsCoop() {
  const load = useCallback(() => api.coopSettings(), [])
  const { data, error, loading } = useApiData(load)

  return (
    <section>
      <h1>Settings → Co-op overflow</h1>
      {error ? <p className="error">{error}</p> : null}
      {loading && !data ? <p>Loading…</p> : null}
      {data ? (
        <CoopForm
          settings={data}
          save={api.saveCoopSettings}
          test={api.testCoop}
        />
      ) : null}
    </section>
  )
}
