import { useCallback, useEffect, useState } from 'react'
import { api } from './api'
import { bytes } from './format'
import { useApiData } from './useApiData'
import { PageHead, Pill } from './ui'
import type { AiModel, DownloadProgress, MachinesResponse, ModelsResponse } from './types'

interface MachinesData {
  machines: MachinesResponse
  models: ModelsResponse
  progress: DownloadProgress
}

function ModelRow({
  model,
  onUse,
  busy,
}: {
  model: AiModel
  onUse: (model: string) => void
  busy: boolean
}) {
  return (
    <li className="model-row">
      <span className="model-name">
        <strong>{model.name}</strong>
        <span className="muted small">{bytes(model.size_bytes)}</span>
      </span>
      {model.in_use_for_members ? (
        <Pill tone="ready">In use for members</Pill>
      ) : (
        <button
          type="button"
          className="btn btn-secondary btn-sm"
          disabled={busy}
          onClick={() => onUse(model.id)}
        >
          Use for members
        </button>
      )}
    </li>
  )
}

export function Machines() {
  const load = useCallback(async (): Promise<MachinesData> => {
    const [machines, models, progress] = await Promise.all([
      api.machines(),
      api.models(),
      api.downloadProgress(),
    ])
    return { machines, models, progress }
  }, [])

  const { data, error, loading, reload } = useApiData(load)
  const [downStarting, setDownStarting] = useState<string | null>(null)
  const [message, setMessage] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)

  // Refresh every 5 seconds while the page is open.
  useEffect(() => {
    const timer = setInterval(reload, 5000)
    return () => clearInterval(timer)
  }, [reload])

  const chooseForMembers = async (model: string) => {
    setBusy(true)
    setMessage(null)
    try {
      await api.setMemberModel(model)
      setMessage(`${model} is now the AI model members use.`)
      reload()
    } catch (cause) {
      setMessage(cause instanceof Error ? cause.message : String(cause))
    } finally {
      setBusy(false)
    }
  }

  const download = async (model: string) => {
    setMessage(null)
    setDownStarting(model)
    try {
      await api.downloadModel(model)
      reload()
    } catch (cause) {
      setDownStarting(null)
      setMessage(cause instanceof Error ? cause.message : String(cause))
    }
  }

  const machine = data?.machines.this_machine
  const onDevice = data?.models.models.filter((model) => model.downloaded) ?? []
  const downloadable =
    data?.models.models.filter(
      (model) => model.fits_hardware && !model.downloaded,
    ) ?? []
  const progress = data?.progress
  const downloading =
    progress?.state === 'downloading' ||
    (downStarting !== null &&
      progress?.state !== 'done' &&
      progress?.state !== 'failed')

  return (
    <section className="stack">
      <PageHead
        title="Your machines"
        intro="See the computer that runs AI here, choose the AI model members use, and get another model."
      />
      {error ? <p className="error-text">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      {message ? (
        <p className="small" role="status">
          {message}
        </p>
      ) : null}

      {data && !data.machines.reachable ? (
        <div className="notice notice-danger" role="alert">
          <strong>The AI service on this computer is not answering.</strong>
          <p>
            Try restarting this computer. If it still does not answer, restart
            the TownCompute service.
          </p>
        </div>
      ) : null}

      {data && data.machines.reachable && machine ? (
        <>
          <div className="card machine-card">
            <div className="settings-head">
              <h2>{machine.name}</h2>
              <p className="muted">This computer</p>
            </div>
            <dl className="machine-facts">
              <div>
                <dt>Graphics</dt>
                <dd>{machine.gpu_name ?? 'No graphics card found'}</dd>
              </div>
              <div>
                <dt>Memory</dt>
                <dd>
                  {bytes(machine.memory_free_bytes)} free of{' '}
                  {bytes(machine.memory_total_bytes)}
                </dd>
              </div>
              <div>
                <dt>Free disk space</dt>
                <dd>{bytes(machine.disk_free_bytes)}</dd>
              </div>
              <div>
                <dt>Right now</dt>
                <dd>
                  <Pill tone={machine.busy ? 'warn' : 'ready'}>
                    {machine.busy ? 'Busy' : 'Idle'}
                  </Pill>{' '}
                  <span className="muted small">
                    {machine.queued === 1
                      ? '1 person waiting'
                      : `${machine.queued} people waiting`}
                  </span>
                </dd>
              </div>
            </dl>
            {machine.paused_reason ? (
              <p className="small muted">Paused: {machine.paused_reason}</p>
            ) : null}
          </div>

          <div className="card">
            <div className="settings-head">
              <h2>AI models on this computer</h2>
              <p className="muted">
                Members use the model marked “In use for members”.
              </p>
            </div>
            {data.models.reachable === false ? (
              <p className="error-text">
                {data.models.message ?? 'The list of AI models is not available.'}
              </p>
            ) : onDevice.length === 0 ? (
              <p className="muted">No AI models are on this computer yet.</p>
            ) : (
              <ul className="model-list" data-testid="models-on-device">
                {onDevice.map((model) => (
                  <ModelRow
                    key={model.id}
                    model={model}
                    onUse={(id) => void chooseForMembers(id)}
                    busy={busy}
                  />
                ))}
              </ul>
            )}
          </div>

          <div className="card">
            <div className="settings-head">
              <h2>Get another AI model</h2>
              <p className="muted">Models that fit this computer.</p>
            </div>
            {downloadable.length === 0 ? (
              <p className="muted">
                Every AI model that fits is already on this computer.
              </p>
            ) : (
              <ul className="model-list" data-testid="models-to-download">
                {downloadable.map((model) => (
                  <li className="model-row" key={model.id}>
                    <span className="model-name">
                      <strong>{model.name}</strong>
                      <span className="muted small">
                        {bytes(model.size_bytes)}
                      </span>
                    </span>
                    <button
                      type="button"
                      className="btn btn-primary btn-sm"
                      disabled={downloading}
                      onClick={() => void download(model.id)}
                    >
                      Download
                    </button>
                  </li>
                ))}
              </ul>
            )}
            {downloading ? (
              <div className="download-status">
                <p>
                  Downloading {progress?.model ?? downStarting ?? 'the AI model'}
                  …
                </p>
                <div
                  className="download-bar"
                  role="progressbar"
                  aria-label="Downloading the AI model"
                >
                  <span />
                </div>
              </div>
            ) : null}
            {progress?.state === 'done' ? (
              <p className="small muted">
                Download finished: {progress.model}.
              </p>
            ) : null}
            {progress?.state === 'failed' ? (
              <p className="error-text">
                {progress.message ?? 'The download did not finish.'}
              </p>
            ) : null}
          </div>

          <p className="muted" data-testid="circle-count">
            Other computers in your circle: {data.machines.peers?.count ?? 0}
          </p>
        </>
      ) : null}
    </section>
  )
}
