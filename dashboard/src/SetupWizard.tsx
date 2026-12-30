import { useCallback, useEffect, useRef, useState } from 'react'
import { Link, useNavigate } from 'react-router-dom'
import { answeredByText } from './answeredBy'
import { api } from './api'
import { bytes } from './format'
import { useAuth } from './auth'
import { useT } from './i18n'
import { DOWNLOAD_INTERRUPTED, downloadPercent, LOST_DOWNLOAD, sameModel, starterModels } from './models'
import { RESTART_HOW, restartPending } from './restart'
import {
  canLeaveModelStep,
  cleanHost,
  defaultPort,
  downloadEstimate,
  hostError,
  httpsOn,
  NO_HTTPS_WARNING,
  modelBlurb,
  quickStartUrl,
  recommendedModel,
  STEP_COUNT,
  WIZARD_STEPS,
} from './setupSteps'
import type { TlsMode } from './setupSteps'
import { AutomaticHttpsForm } from './AutomaticHttps'
import type {
  AiModel,
  CertificateInfo,
  DownloadProgress,
  ModelsResponse,
  SetupWizardState,
  StarterModel,
  TestChatResult,
} from './types'

function message(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

/** One-line status the steps share. */
function Status({ error, note }: { error: string | null; note: string | null }) {
  return (
    <>
      {error ? (
        <p className="form-error" role="alert">
          {error}
        </p>
      ) : null}
      {note ? (
        <p className="muted small" role="status">
          {note}
        </p>
      ) : null}
    </>
  )
}

export function SetupWizard() {
  const navigate = useNavigate()
  const { t } = useT()
  const [state, setState] = useState<SetupWizardState | null>(null)
  const [loadError, setLoadError] = useState<string | null>(null)
  const [step, setStep] = useState(1)
  const headingRef = useRef<HTMLHeadingElement>(null)
  const shownStep = useRef(step)

  // When Continue or Skip changes the step, move focus to the new heading so
  // keyboard and screen-reader users land on the new content.
  useEffect(() => {
    if (shownStep.current === step) return
    shownStep.current = step
    headingRef.current?.focus()
  }, [step])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)

  // Step 2: the address.
  const [host, setHost] = useState('')
  const [port, setPort] = useState('8090')

  // Step 3: HTTPS.
  // No choice is selected until the person picks one (finding 4). The saved
  // mode still decides the address shown elsewhere when the step is skipped.
  const [tlsChoice, setTlsChoice] = useState<TlsMode | null>(null)
  const [savedTlsMode, setSavedTlsMode] = useState<TlsMode | null>(null)
  const [certPath, setCertPath] = useState('')
  const [keyPath, setKeyPath] = useState('')
  const [certInfo, setCertInfo] = useState<CertificateInfo | null>(null)
  const [generated, setGenerated] = useState(false)
  // A saved HTTPS choice takes effect at the next start. The hub compares the
  // saved mode with the running one, so this survives a reload of the page.
  const [restartNeeded, setRestartNeeded] = useState(false)
  const readRestart = useCallback(async () => {
    try {
      const report = await api.health()
      setRestartNeeded(restartPending(report))
    } catch {
      // Keep what is shown; the next save or step asks again.
    }
  }, [])

  // Step 4: the AI model.
  const [models, setModels] = useState<ModelsResponse | null>(null)
  const [modelsError, setModelsError] = useState<string | null>(null)
  const [progress, setProgress] = useState<DownloadProgress | null>(null)
  const [modelBusy, setModelBusy] = useState<string | null>(null)
  const [memberModel, setMemberModel] = useState<string | null>(null)
  const [polling, setPolling] = useState(false)

  // Step 5: the test chat.
  const [question, setQuestion] = useState(
    'Say hello and tell me in one sentence what you can help with.',
  )
  const [testResult, setTestResult] = useState<TestChatResult | null>(null)
  const [testError, setTestError] = useState<string | null>(null)
  const [testBusy, setTestBusy] = useState(false)

  // Step 7: the quick-start sheet.
  const [contact, setContact] = useState('')

  useEffect(() => {
    let live = true
    api
      .setupWizard()
      .then((value) => {
        if (!live) return
        setState(value)
        setStep(value.step)
        setHost(value.public_host ?? '')
        setPort(String(value.public_port ?? defaultPort(value.tls_mode)))
        setSavedTlsMode(value.tls_mode ?? null)
        setCertPath(value.tls_cert_path ?? '')
        setKeyPath(value.tls_key_path ?? '')
        setGenerated(value.tls_mode === 'self_signed')
        setMemberModel(value.member_model)
        setContact(value.support_contact ?? '')
      })
      .catch((cause: unknown) => {
        if (live) setLoadError(message(cause))
      })
    return () => {
      live = false
    }
  }, [])

  const loadModels = useCallback(async () => {
    try {
      const value = await api.models()
      setModels(value)
      setMemberModel(value.member_model)
      setModelsError(null)
      return value
    } catch (cause) {
      setModelsError(message(cause))
      return null
    }
  }, [])

  useEffect(() => {
    // Reading the model list is an external fetch that lands in state.
    // oxlint-disable-next-line react/set-state-in-effect
    if (step === 4) void loadModels()
  }, [step, loadModels])

  useEffect(() => {
    // Reading the hub's health is an external fetch that lands in state.
    // oxlint-disable-next-line react/set-state-in-effect
    if (step >= 3) void readRestart()
  }, [step, readRestart])

  // A download may already be running: the page was reloaded, or left and
  // opened again.
  useEffect(() => {
    if (step !== 4) return
    let live = true
    api
      .downloadProgress()
      .then((value) => {
        if (!live || value.state !== 'downloading') return
        setProgress(value)
        setModelBusy(value.model ?? null)
        setPolling(true)
      })
      .catch(() => {
        // The model list on this step reports a hub that does not answer.
      })
    return () => {
      live = false
    }
  }, [step])

  useEffect(() => {
    if (!polling) return
    let misses = 0
    const timer = setInterval(async () => {
      try {
        const value = await api.downloadProgress()
        misses = 0
        // `idle` here means the hub restarted and forgot the download.
        if (value.state === 'idle') {
          setPolling(false)
          setModelBusy(null)
          setProgress(null)
          setError(DOWNLOAD_INTERRUPTED)
          await loadModels()
          return
        }
        setProgress(value)
        if (value.state === 'done' || value.state === 'failed') {
          setPolling(false)
          setModelBusy(null)
          const fresh = await loadModels()
          // A starter model that just arrived becomes the members' model.
          if (
            value.state === 'done' &&
            fresh &&
            value.model &&
            fresh.starter_models.some((entry) => entry.name === value.model)
          ) {
            try {
              const saved = await api.setMemberModel(value.model)
              setMemberModel(saved.member_model)
            } catch {
              // The person can still choose it by hand on this step.
            }
          }
        }
      } catch {
        misses += 1
        if (misses < 3) return
        setPolling(false)
        setModelBusy(null)
        setProgress(null)
        setError(LOST_DOWNLOAD)
      }
    }, 2000)
    return () => clearInterval(timer)
  }, [polling, loadModels])

  const saveStep = useCallback(
    async (next: number) => {
      const saved = await api.saveSetup({ step: next })
      setState(saved)
      setStep(next)
      setError(null)
      setNote(null)
    },
    [],
  )

  const back = async () => {
    if (step <= 1) return
    setBusy(true)
    try {
      await saveStep(step - 1)
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  const skip = async () => {
    if (step >= STEP_COUNT) return
    setBusy(true)
    try {
      await saveStep(step + 1)
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  const continueStep = async () => {
    setBusy(true)
    setError(null)
    setNote(null)
    try {
      if (step === 2) {
        const problem = hostError(host)
        if (problem) {
          setError(problem)
          return
        }
        const portNumber = Number.parseInt(port, 10)
        if (!Number.isInteger(portNumber) || portNumber < 1 || portNumber > 65535) {
          setError('Enter a port between 1 and 65535.')
          return
        }
        const saved = await api.saveSetup({
          step: 3,
          public_host: cleanHost(host),
          public_port: portNumber,
        })
        setState(saved)
        setHost(saved.public_host ?? cleanHost(host))
        setStep(3)
        return
      }
      if (step === 3) {
        if (tlsChoice === null) {
          setError('Choose how members should reach TownCompute.')
          return
        }
        if (tlsChoice === 'cert') {
          const saved = await api.saveTls({
            mode: 'cert',
            cert_path: certPath.trim(),
            key_path: keyPath.trim(),
          })
          setCertInfo(saved.certificate ?? null)
          setSavedTlsMode('cert')
          await readRestart()
        } else if (tlsChoice === 'none') {
          const saved = await api.saveTls({ mode: 'none' })
          setSavedTlsMode('none')
          await readRestart()
        } else if (tlsChoice === 'acme') {
          // The Automatic certificate form saves the ACME settings itself.
        } else if (!generated) {
          setError('Make the test certificate first, or skip this step.')
          return
        }
        await saveStep(4)
        return
      }
      if (step === 4) {
        if (!canLeaveModelStep(memberModel, downloadedNames)) {
          setError('Choose a model that is already on this computer.')
          return
        }
        await saveStep(5)
        return
      }
      if (step < STEP_COUNT) {
        await saveStep(step + 1)
      }
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  const makeTestCertificate = async () => {
    setBusy(true)
    setError(null)
    try {
      const saved = await api.saveTls({ mode: 'self_signed' })
      setCertInfo(saved.certificate ?? null)
      setSavedTlsMode('self_signed')
      await readRestart()
      setGenerated(true)
      setTlsChoice('self_signed')
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  const checkCertificate = async () => {
    setBusy(true)
    setError(null)
    setCertInfo(null)
    try {
      const info = await api.checkCertificate(certPath.trim(), keyPath.trim())
      setCertInfo(info)
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  const chooseModel = async (model: AiModel) => {
    setModelBusy(model.id)
    setError(null)
    try {
      const saved = await api.setMemberModel(model.id)
      setMemberModel(saved.member_model)
      await loadModels()
    } catch (cause) {
      setError(message(cause))
    } finally {
      setModelBusy(null)
    }
  }

  const downloadModel = async (model: string) => {
    setModelBusy(model)
    setProgress(null)
    setError(null)
    try {
      await api.downloadModel(model)
      setProgress({ state: 'downloading', model })
      setPolling(true)
    } catch (cause) {
      setError(message(cause))
      setModelBusy(null)
    }
  }

  const sendTest = async () => {
    setTestBusy(true)
    setTestError(null)
    setTestResult(null)
    try {
      setTestResult(await api.testChat(question))
    } catch (cause) {
      setTestError(message(cause))
    } finally {
      setTestBusy(false)
    }
  }

  const finish = async () => {
    setBusy(true)
    setError(null)
    try {
      await api.saveSetup({ completed: true, contact: contact.trim() })
      navigate('/activity', { replace: true })
    } catch (cause) {
      setError(message(cause))
    } finally {
      setBusy(false)
    }
  }

  if (loadError) {
    return (
      <main className="auth-screen">
        <div className="auth-card">
          <h1>Setup</h1>
          <p className="form-error" role="alert">
            {loadError}
          </p>
          <Link to="/activity">Back to the dashboard</Link>
        </div>
      </main>
    )
  }
  if (!state) {
    return (
      <main className="auth-screen">
        <p className="loading">Loading setup…</p>
      </main>
    )
  }

  const modelRows = models?.models ?? []
  const { all: starters } = starterModels(
    models?.starter_models ?? [],
    modelRows,
  )
  const starterFor = (model: AiModel): StarterModel | undefined =>
    starters.find((entry) => sameModel(entry.name, model.name) || sameModel(entry.name, model.id))
  const downloaded = modelRows.filter((model) => model.downloaded)
  const downloadable = modelRows.filter((model) => model.fits_hardware && !model.downloaded)
  const otherDownloadable = downloadable.filter((model) => !starterFor(model))
  const downloadedNames = downloaded.flatMap((model) => [model.name, model.id])
  const recommended = models ? recommendedModel(modelRows) : null
  const downloading = progress?.state === 'downloading' || polling
  const progressPercent = downloadPercent(progress)
  const effectiveTls = tlsChoice ?? savedTlsMode
  const address = quickStartUrl(host, Number.parseInt(port, 10), effectiveTls)
  const lastStep = step === STEP_COUNT

  return (
    <main className="wizard-screen">
      <div className="wizard">
        <nav className="wizard-steps" aria-label="Setup steps">
          <p className="wizard-brand">Set up TownCompute</p>
          <ol>
            {WIZARD_STEPS.map((entry, index) => (
              <li
                key={entry.title}
                className={
                  index + 1 === step
                    ? 'wizard-step current'
                    : index + 1 < step
                      ? 'wizard-step done'
                      : 'wizard-step'
                }
                aria-current={index + 1 === step ? 'step' : undefined}
              >
                <span className="wizard-step-number">{index + 1}</span>
                <span>
                  {entry.title}
                  <small>{entry.detail}</small>
                </span>
              </li>
            ))}
          </ol>
          <Link className="wizard-exit" to="/activity">
            Save and come back later
          </Link>
        </nav>

        <section className="wizard-main" aria-labelledby="wizard-heading">
          <p className="wizard-progress" role="status" aria-live="polite">
            Step {step} of {STEP_COUNT}: {WIZARD_STEPS[step - 1].title}
          </p>
          <h1 id="wizard-heading" ref={headingRef} tabIndex={-1}>
            {WIZARD_STEPS[step - 1].title}
          </h1>

          {restartNeeded && step >= 3 ? (
            <div className="notice notice-warn quickstart-controls" role="status" data-testid="restart-needed">
              <strong>HTTPS choice saved. A restart is needed.</strong>
              <p>{RESTART_HOW}</p>
            </div>
          ) : null}

          {step === 1 ? (
            <div className="stack">
              <p>
                <strong>{state.org_name}</strong> is created, and the first admin
                account is ready. The next steps set the address, HTTPS, the AI
                model and a test chat. You can stop after any step and come back.
              </p>
              <p className="muted small">
                Step 1 is complete. Nothing to change here.
              </p>
            </div>
          ) : null}

          {step === 2 ? (
            <div className="stack">
              <p>
                This is the address members type in a web browser, like{' '}
                <code>ai.example.org</code> or the name of this computer.
              </p>
              <div className="field">
                <label htmlFor="wizard-host">Address</label>
                <input
                  id="wizard-host"
                  type="text"
                  autoComplete="off"
                  value={host}
                  onChange={(event) => setHost(event.target.value)}
                  aria-invalid={host !== '' && hostError(host) ? 'true' : undefined}
                />
                {host !== '' && hostError(host) ? (
                  <span className="field-error">{hostError(host)}</span>
                ) : null}
                <span className="field-help">
                  The name or number people type to reach this computer. Pick
                  one of the suggestions if you are not sure.
                </span>
              </div>
              {state.suggestions.hostnames.length + state.suggestions.addresses.length > 0 ? (
                <div className="field">
                  <span className="field-label">Suggestions from this computer</span>
                  <div className="btn-row">
                    {[...state.suggestions.hostnames, ...state.suggestions.addresses].map(
                      (suggestion, index) => (
                        <button
                          key={suggestion}
                          type="button"
                          className="btn btn-secondary btn-sm"
                          onClick={() => setHost(suggestion)}
                        >
                          {suggestion}
                          {index === 0 ? (
                            <strong className="suggestion-recommended">
                              {' '}
                              Recommended
                            </strong>
                          ) : null}
                        </button>
                      ),
                    )}
                  </div>
                </div>
              ) : null}
              <details className="details">
                <summary>Advanced</summary>
                <div className="field">
                  <label htmlFor="wizard-port">Port</label>
                  <input
                    id="wizard-port"
                    type="number"
                    inputMode="numeric"
                    min="1"
                    max="65535"
                    value={port}
                    onChange={(event) => setPort(event.target.value)}
                  />
                  <span className="field-help">
                    The number after the address. Leave it unless your network
                    needs a different one.
                  </span>
                </div>
              </details>
            </div>
          ) : null}

          {step === 3 ? (
            <div className="stack">
              <p>
                HTTPS keeps what members type private on the way to this computer.
              </p>
              <fieldset className="field">
                <legend>How should members reach TownCompute?</legend>
                <p className="muted small">
                  A certificate is a file that lets browsers trust this computer.
                </p>
                <label className="choice choice-block">
                  <span className="choice-line">
                    <input
                      type="radio"
                      name="tls-choice"
                      value="self_signed"
                      checked={tlsChoice === 'self_signed'}
                      onChange={() => setTlsChoice('self_signed')}
                    />
                    Make a test certificate
                  </span>
                  <span className="choice-note">
                    Works now; browsers show a warning the first time.
                  </span>
                </label>
                <label className="choice choice-block">
                  <span className="choice-line">
                    <input
                      type="radio"
                      name="tls-choice"
                      value="cert"
                      checked={tlsChoice === 'cert'}
                      onChange={() => setTlsChoice('cert')}
                    />
                    I already have a certificate
                  </span>
                  <span className="choice-note">
                    For an organization with its own certificate files.
                  </span>
                </label>
                <label className="choice choice-block">
                  <span className="choice-line">
                    <input
                      type="radio"
                      name="tls-choice"
                      value="acme"
                      checked={tlsChoice === 'acme'}
                      onChange={() => setTlsChoice('acme')}
                    />
                    Automatic certificate (Let&apos;s Encrypt)
                  </span>
                  <span className="choice-note">
                    TownCompute gets and renews a trusted certificate for a
                    public address.
                  </span>
                </label>
                <label className="choice choice-block">
                  <span className="choice-line">
                    <input
                      type="radio"
                      name="tls-choice"
                      value="none"
                      checked={tlsChoice === 'none'}
                      onChange={() => setTlsChoice('none')}
                    />
                    Not now
                  </span>
                  <span className="choice-note">
                    Members can connect, but without encryption.
                  </span>
                </label>
              </fieldset>

              {tlsChoice === 'cert' ? (
                <div className="stack">
                  <div className="field">
                    <label htmlFor="wizard-cert">Certificate file (.pem)</label>
                    <input
                      id="wizard-cert"
                      type="text"
                      autoComplete="off"
                      value={certPath}
                      onChange={(event) => setCertPath(event.target.value)}
                    />
                  </div>
                  <div className="field">
                    <label htmlFor="wizard-key">Private key file (.pem)</label>
                    <input
                      id="wizard-key"
                      type="text"
                      autoComplete="off"
                      value={keyPath}
                      onChange={(event) => setKeyPath(event.target.value)}
                    />
                  </div>
                  <div className="btn-row">
                    <button
                      type="button"
                      className="btn btn-secondary"
                      disabled={busy || !certPath.trim() || !keyPath.trim()}
                      onClick={() => void checkCertificate()}
                    >
                      Check certificate
                    </button>
                  </div>
                  {certInfo ? (
                    <p className="muted small" role="status">
                      Issued by {certInfo.issuer}. Expires {certInfo.expires_at}.
                    </p>
                  ) : null}
                </div>
              ) : null}

              {tlsChoice === 'self_signed' ? (
                <div className="notice notice-warn" role="note">
                  <strong>Browsers will show a warning. Use this only for testing.</strong>
                  <p>
                    TownCompute makes a certificate for this address and keeps it
                    in {state.data_dir}.
                  </p>
                  <div className="btn-row">
                    <button
                      type="button"
                      className="btn btn-secondary"
                      disabled={busy}
                      onClick={() => void makeTestCertificate()}
                    >
                      {generated ? 'Make a new test certificate' : 'Make a test certificate'}
                    </button>
                  </div>
                  {generated && certInfo ? (
                    <p className="muted small" role="status">
                      A test certificate now covers {certInfo.host}. Expires{' '}
                      {certInfo.expires_at}.
                    </p>
                  ) : null}
                </div>
              ) : null}

              {tlsChoice === 'acme' ? (
                <AutomaticHttpsForm
                  initialDomain={host}
                  onSaved={() => void readRestart()}
                />
              ) : null}

              {tlsChoice === 'none' ? (
                <div className="notice notice-warn" role="alert">
                  <strong>No encryption.</strong>
                  <p>{NO_HTTPS_WARNING}</p>
                </div>
              ) : null}

            </div>
          ) : null}

          {step === 4 ? (
            <div className="stack">
              <p>Pick the AI model that answers members on this computer.</p>
              {modelsError ? <p className="error-text" role="alert">{modelsError}</p> : null}
              {models && !models.reachable ? (
                <div className="notice notice-danger" role="alert">
                  <strong>The AI service on this computer is not answering.</strong>
                  <p>
                    You can skip this step for now. <Link to="/machines">Open Your
                    computers</Link> to check it.
                  </p>
                </div>
              ) : null}
              {downloaded.length > 0 ? (
                <div className="field">
                  <span className="field-label">On this computer</span>
                  <ul className="model-list">
                    {downloaded.map((model) => {
                      const starter = starterFor(model)
                      return (
                        <li key={model.id} className="model-row">
                          <label className="choice">
                            <input
                              type="radio"
                              name="member-model"
                              value={model.id}
                              checked={
                                memberModel !== null &&
                                memberModel.replace(/:latest$/, '') ===
                                  model.name.replace(/:latest$/, '')
                              }
                              onChange={() => void chooseModel(model)}
                              disabled={modelBusy !== null}
                            />
                            <span>
                              {starter?.label ?? model.name}{' '}
                              <span className="muted small">{bytes(model.size_bytes)}</span>
                              {starter?.recommended || model.id === recommended ? (
                                <strong className="suggestion-recommended">
                                  {' '}{t('models.recommended')}
                                </strong>
                              ) : null}
                              <span className="muted small block">
                                {starter?.speed_quality ?? modelBlurb(model.size_bytes)}
                              </span>
                            </span>
                          </label>
                        </li>
                      )
                    })}
                  </ul>
                </div>
              ) : models && models.reachable ? (
                <p className="muted">
                  No computer provides an AI model yet. Download one below.
                </p>
              ) : null}

              {starters.length > 0 ? (
                <div className="field">
                  <span className="field-label">Starter models</span>
                  <ul className="model-list" data-testid="starter-models">
                    {starters.map((starter) => (
                      <li key={starter.name} className="model-row">
                        <span>
                          <strong>{starter.label}</strong>{' '}
                          <span className="muted small">
                            {bytes(starter.size_bytes)} · {starter.license}
                          </span>
                          {starter.recommended ? (
                            <strong className="suggestion-recommended">
                              {' '}{t('models.recommended')}
                            </strong>
                          ) : null}
                          <span className="muted small block">{starter.speed_quality}</span>
                          {!starter.downloaded && downloadEstimate(starter.size_bytes) ? (
                            <span className="muted small block">
                              Download takes {downloadEstimate(starter.size_bytes)}.
                            </span>
                          ) : null}
                        </span>
                        {starter.downloaded ? (
                          <span className="muted small">{t('models.downloaded')}</span>
                        ) : (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={modelBusy !== null || downloading}
                            onClick={() => void downloadModel(starter.name)}
                          >
                            {t('models.download')}
                          </button>
                        )}
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}

              {otherDownloadable.length > 0 ? (
                <div className="field">
                  <span className="field-label">Models your group offers</span>
                  <ul className="model-list">
                    {otherDownloadable.map((model) => (
                      <li key={model.id} className="model-row">
                        <span>
                          {model.name}{' '}
                          <span className="muted small">{bytes(model.size_bytes)}</span>
                          {model.id === recommended ? (
                            <strong className="suggestion-recommended">
                              {' '}{t('models.recommended')}
                            </strong>
                          ) : null}
                          <span className="muted small block">
                            {modelBlurb(model.size_bytes)}
                          </span>
                        </span>
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={modelBusy !== null || downloading}
                          onClick={() => void downloadModel(model.id)}
                        >
                          {t('models.download')}
                        </button>
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}

              {progress ? (
                <div className="muted small" role="status">
                  {progress.state === 'downloading' ? (
                    <>
                      <p>{t('models.downloading', { model: progress.model ?? 'the model' })}</p>
                      <progress
                        className="model-progress"
                        data-testid="download-progress"
                        value={progress.bytes_done ?? 0}
                        max={progress.bytes_total ?? undefined}
                        aria-label={t('models.downloading', {
                          model: progress.model ?? 'the model',
                        })}
                      />
                      {progressPercent !== null ? <p>{progressPercent}%</p> : null}
                    </>
                  ) : progress.state === 'done' ? (
                    <p>{t('models.ready')}</p>
                  ) : progress.state === 'failed' ? (
                    <p>{t('models.failed', { message: progress.message ?? 'unknown error' })}</p>
                  ) : null}
                </div>
              ) : null}
            </div>
          ) : null}

          {step === 5 ? (
            <div className="stack">
              <p>
                Send one question through TownCompute and see the answer. The line
                under the answer says who answered.
              </p>
              <div className="field">
                <label htmlFor="wizard-question">Test question</label>
                <textarea
                  id="wizard-question"
                  rows={3}
                  value={question}
                  onChange={(event) => setQuestion(event.target.value)}
                />
              </div>
              <div className="btn-row">
                <button
                  type="button"
                  className="btn btn-primary"
                  disabled={testBusy || question.trim() === ''}
                  onClick={() => void sendTest()}
                >
                  {testBusy ? 'Sending…' : 'Send a test question'}
                </button>
              </div>
              {testResult ? (
                <div className="card stack" role="status">
                  <p>{testResult.answer}</p>
                  <p className="muted small" data-testid="wizard-answered-by">
                    {answeredByText(t, {
                      servedBy: testResult.served_by,
                      providerKind: testResult.provider_kind,
                      routedVia: testResult.routed_via,
                      receiptVerified: testResult.receipt_verified,
                    })}
                  </p>
                </div>
              ) : null}
              {testError ? (
                <div className="notice notice-danger" role="alert">
                  <strong>{testError}</strong>
                  <p>
                    <Link to="/machines">Open Your computers</Link> to check the AI
                    service.
                  </p>
                </div>
              ) : null}
            </div>
          ) : null}

          {step === 6 ? (
            <div className="stack">
              <p>
                Members need an invite to sign in. If you set up email, TownCompute
                can send the invite for you. Both are optional.
              </p>
              <div className="btn-row">
                <Link className="btn btn-secondary" to="/people">
                  Add a member
                </Link>
                <Link className="btn btn-secondary" to="/settings">
                  Set up email
                </Link>
              </div>
              <p className="muted small">
                You can do either of these later from the dashboard.
              </p>
            </div>
          ) : null}

          {step === 7 ? (
            !address ? (
              <div className="notice notice-warn" role="alert">
                <strong>No address is saved yet.</strong>
                <p>
                  The quick-start sheet needs the name or number members type to
                  reach this computer.
                </p>
                <div className="btn-row">
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={busy}
                    onClick={() => {
                      setBusy(true)
                      api
                        .saveSetup({ step: 2 })
                        .then(() => setStep(2))
                        .catch((cause: unknown) => setError(message(cause)))
                        .finally(() => setBusy(false))
                    }}
                  >
                    Go back to the Address step
                  </button>
                </div>
              </div>
            ) : (
            <div className="stack">
              {restartNeeded ||
              (savedTlsMode && httpsOn(savedTlsMode) !== (window.location.protocol === 'https:')) ? (
                <div className="notice notice-warn quickstart-controls" role="alert" data-testid="address-not-working">
                  <strong>The address on this sheet does not work yet.</strong>
                  <p>{RESTART_HOW} Then open the address before you hand out the sheet.</p>
                </div>
              ) : null}
              <p className="quickstart-intro">Print this sheet and give it to members.</p>
              <div className="quickstart" id="quickstart">
                <h2>Using AI at {state.org_name}</h2>
                <dl>
                  <div>
                    <dt>Address</dt>
                    <dd>{address || 'No address saved yet'}</dd>
                  </div>
                </dl>
                <h3>How to sign in</h3>
                <ol>
                  <li>Open the address above in a web browser.</li>
                  <li>Sign in with the email and password you were given.</li>
                  <li>Type your question in the box and press Send.</li>
                </ol>
                <h3>How to get help</h3>
                <p>{contact.trim() || 'Ask a staff member of your organization.'}</p>
              </div>
              <div className="field quickstart-controls">
                <label htmlFor="wizard-contact">Who can members ask for help?</label>
                <input
                  id="wizard-contact"
                  type="text"
                  autoComplete="off"
                  value={contact}
                  onChange={(event) => setContact(event.target.value)}
                  placeholder="e.g. the front desk, 555-0100"
                />
                <span className="field-help">
                  This line appears on the printed quick-start sheet.
                </span>
              </div>
              <div className="btn-row quickstart-controls">
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => window.print()}
                >
                  Print this sheet
                </button>
              </div>
            </div>
            )
          ) : null}

          <Status error={error} note={note} />

          <div className="wizard-actions btn-row">
            {step > 1 ? (
              <button
                type="button"
                className="btn btn-secondary"
                disabled={busy}
                onClick={() => void back()}
              >
                Back
              </button>
            ) : null}
            {step > 1 && !lastStep ? (
              <button
                type="button"
                className="btn btn-secondary"
                disabled={busy}
                onClick={() => void skip()}
              >
                Skip for now
              </button>
            ) : null}
            {lastStep ? (
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy}
                onClick={() => void finish()}
              >
                {busy ? 'Finishing…' : 'Finish setup'}
              </button>
            ) : (
              <button
                type="button"
                className="btn btn-primary"
                disabled={busy}
                onClick={() => void continueStep()}
              >
                {busy ? 'Saving…' : 'Continue'}
              </button>
            )}
          </div>
        </section>
      </div>
    </main>
  )
}

const SETUP_DISMISS_KEY = 'tc_setup_checklist_dismissed'

/** A calm, dismissible nudge until the wizard is finished. It is not the
 * yellow health bar; that one is kept for real breakage only. */
export function SetupBanner() {
  const { me } = useAuth()
  const [state, setState] = useState<SetupWizardState | null>(null)
  const [dismissed, setDismissed] = useState<boolean>(() => {
    try {
      return window.localStorage.getItem(SETUP_DISMISS_KEY) === '1'
    } catch {
      return false
    }
  })

  useEffect(() => {
    if (me?.role !== 'staff' || me.staff_role !== 'admin') return
    let live = true
    api
      .setupWizard()
      .then((value) => {
        if (live) setState(value)
      })
      .catch(() => {
        // A banner is a nudge, not a screen; a failed read stays quiet.
      })
    return () => {
      live = false
    }
  }, [me])

  function dismiss() {
    setDismissed(true)
    try {
      window.localStorage.setItem(SETUP_DISMISS_KEY, '1')
    } catch {
      // The choice still applies to this page.
    }
  }

  if (!state || state.completed || dismissed) return null
  const left = Math.max(1, STEP_COUNT - state.step + 1)
  return (
    <div className="setup-checklist" role="status">
      <Link to="/setup">
        Finish setting up: {left} {left === 1 ? 'step' : 'steps'} left
      </Link>
      <button
        type="button"
        className="btn-link setup-checklist-dismiss"
        onClick={dismiss}
      >
        Dismiss
      </button>
    </div>
  )
}
