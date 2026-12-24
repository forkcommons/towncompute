import { useCallback, useEffect, useState } from 'react'
import { api } from './api'
import { useAuth } from './auth'
import { bytes, when } from './format'
import {
  bytesToGb,
  expiryText,
  gbToBytes,
  cannotRun,
  helperName,
  peerLabel,
  restartNotice,
  validateFolderPath,
  validateNickname,
  validateThermalLimit,
} from './lucid'
import { joinCodeFor, offersText, versionText } from './join'
import { useApiData } from './useApiData'
import { Modal, PageHead, Pill } from './ui'
import { useT } from './i18n'
import { downloadPercent, onDiskSource, starterModels } from './models'
import { bigModels as bigModelRows, engineHelp, engineLine } from './strata'
import type {
  DownloadProgress,
  HardwareCheck,
  LucidCluster,
  LucidInvitation,
  LucidModel,
  LucidOverview,
  LucidOverviewOk,
  LucidPeer,
  LucidQuorum,
  StrataSettings,
  StrataStatus,
} from './types'

interface PageData {
  overview: LucidOverview
  progress: DownloadProgress
  strata: StrataSettings | null
}

interface ConfirmRequest {
  title: string
  body: string
  label: string
  run: () => Promise<void>
}

function errorText(cause: unknown): string {
  return cause instanceof Error ? cause.message : String(cause)
}

const STATE_WORDS: Record<string, string> = {
  ok: 'Running',
  ready: 'Ready',
  online: 'Ready',
  running: 'Running',
  degraded: 'Partly ready',
  partial: 'Partly ready',
  offline: 'Not running',
  stopped: 'Stopped',
  error: 'Problem',
  pending: 'Starting',
  warming: 'Starting',
  queued: 'Waiting',
  unknown: 'Not known',
}

/** Turn a service status code into words a director can read. */
function plainState(value: string | null | undefined): string {
  if (!value) return STATE_WORDS.unknown
  return STATE_WORDS[value.toLowerCase()] ?? value.replace(/_/g, ' ')
}

/** Which disk the free-space number is about, e.g. "C: (LUCID models)". */
function diskLabel(path: string | null | undefined, own: boolean): string | null {
  if (!path) return null
  const drive = /^([A-Za-z]:)/.exec(path)
  return `${drive ? drive[1] : path} (${own ? 'AI' : 'LUCID'} models)`
}

function stateTone(state: string | undefined): 'ready' | 'warn' | 'danger' | 'off' {
  const value = (state ?? '').toLowerCase()
  if (value === 'ready' || value === 'online' || value === 'connected') return 'ready'
  if (value === 'blocked' || value === 'refused') return 'danger'
  if (value === 'waiting' || value === 'stale' || value === 'loading') return 'warn'
  return 'off'
}

function QuorumRow({ quorum }: { quorum: LucidQuorum }) {
  return (
    <li className="model-row">
      <span className="model-name">
        <strong>{quorum.model}</strong>
        <span className="muted small">
          {quorum.online_slices} of {quorum.required_slices} parts ready
          {quorum.reason ? ` — ${quorum.reason}` : ''}
        </span>
      </span>
      <Pill tone={stateTone(quorum.state)}>{plainState(quorum.state)}</Pill>
    </li>
  )
}

export function Machines() {
  const { me } = useAuth()
  const { t } = useT()
  const isAdmin = me?.staff_role === 'admin'

  const load = useCallback(async (): Promise<PageData> => {
    // Download progress is an admin-only route; plain staff may read the page
    // without it.
    const [overview, progress, strata] = await Promise.all([
      api.lucidOverview(),
      isAdmin
        ? api.downloadProgress()
        : Promise.resolve({ state: 'idle' } as DownloadProgress),
      // Older services may not know the Strata route yet.
      api.strataSettings().catch(() => null),
    ])
    return { overview, progress, strata }
  }, [isAdmin])

  const { data, error, loading, reload } = useApiData(load)
  const [busy, setBusy] = useState<string | null>(null)
  const [message, setMessage] = useState<string | null>(null)
  const [confirm, setConfirm] = useState<ConfirmRequest | null>(null)
  const [downStarting, setDownStarting] = useState<string | null>(null)

  // Sharing rule drafts (null means "use the value from LUCID").
  const [pauseDraft, setPauseDraft] = useState<boolean | null>(null)
  const [thermalDraft, setThermalDraft] = useState<string | null>(null)
  const [autoBattery, setAutoBattery] = useState<boolean | null>(null)
  const [serveContent, setServeContent] = useState<boolean | null>(null)
  const [helperDraft, setHelperDraft] = useState<string | null>(null)

  // Circle invitation and join.
  const [invitation, setInvitation] = useState<LucidInvitation | null>(null)
  const [joinCode, setJoinCode] = useState('')
  const [joinResult, setJoinResult] = useState<string | null>(null)

  // Peer nicknames.
  const [nicknameDrafts, setNicknameDrafts] = useState<Record<string, string>>({})

  // Model folders.
  const [folderPath, setFolderPath] = useState('')

  // Big-model plan.
  const [planModel, setPlanModel] = useState('')
  const [planPeers, setPlanPeers] = useState<Record<string, { checked: boolean; gb: string }>>({})
  const [plan, setPlan] = useState<{ required_memory_bytes: number; signed_plan: unknown } | null>(
    null,
  )
  const [runInput, setRunInput] = useState('')

  useEffect(() => {
    if (invitation) {
      const timer = setTimeout(() => setInvitation(null), 15 * 60 * 1000)
      return () => clearTimeout(timer)
    }
  }, [invitation])

  const overview = data?.overview
  const ok = overview && overview.reachable ? (overview as LucidOverviewOk) : null
  // TownCompute's own engine. It cannot do everything that LUCID can, so the
  // page hides those controls.
  const own = ok?.engine === 'own'
  // LUCID's free-space number is for the disk that holds its model folder. The
  // own engine has its own folder, which is not in this list.
  const lucidDisk = diskLabel(
    own ? ok?.this_machine?.disk_free_path : (ok?.model_dirs?.[0] ?? ok?.this_machine?.disk_free_path),
    own,
  )
  const settings = ok?.settings
  const cluster: LucidCluster | null = ok?.cluster ?? null
  const progress = data?.progress
  const strata = data?.strata ?? null
  // The installer's hardware check is read once; it does not change while the
  // page is open, so it stays out of the page's reload path.
  const [hardware, setHardware] = useState<HardwareCheck | null>(null)
  useEffect(() => {
    let live = true
    api
      .hardwareCheck()
      .then((value) => {
        if (live) setHardware(value)
      })
      .catch(() => {
        // An older service has no hardware-check route yet.
      })
    return () => {
      live = false
    }
  }, [])
  // "Check again" replaces the status from the last page load.
  const [checkedStatus, setCheckedStatus] = useState<StrataStatus | null>(null)
  const strataStatus = checkedStatus ?? strata?.status ?? null
  const [checkingStrata, setCheckingStrata] = useState(false)

  const act = async (label: string, run: () => Promise<string | void>) => {
    setBusy(label)
    setMessage(null)
    let succeeded = false
    try {
      const text = await run()
      if (text) setMessage(text)
      succeeded = true
      reload()
    } catch (cause) {
      setMessage(errorText(cause))
    } finally {
      setBusy(null)
    }
    return succeeded
  }

  const saveSettings = (input: Record<string, unknown>, label: string) =>
    act(label, async () => {
      const result = await api.saveLucidSettings(input)
      // Keep the switch where the person put it: the reload that follows can
      // take a moment, and clearing this first would flip it back briefly.
      setThermalDraft(null)
      setAutoBattery(null)
      setServeContent(null)
      setHelperDraft(null)
      return (
        restartNotice(result.restart_required) ??
        'Saved. This computer follows the new sharing rules.'
      )
    })

  const chooseForMembers = (model: string) =>
    act(`use ${model}`, async () => {
      await api.setMemberModel(model)
      return `${model} is now the AI model members use.`
    })

  const download = (model: string) => {
    setDownStarting(model)
    void act(`download ${model}`, async () => {
      await api.downloadModel(model)
    })
  }

  const toggleProvide = (model: LucidModel) => {
    if (model.provided) {
      setConfirm({
        title: `Stop offering ${model.name}?`,
        body: 'Other computers in your group will no longer be able to use this model here. Your own members keep using it.',
        label: 'Stop offering',
        run: async () => {
          await act(`stop offering ${model.name}`, async () => {
            await api.provideModel({ model_name: model.name, enable: false })
            return `${model.name} is no longer offered to your group.`
          })
        },
      })
      return
    }
    setConfirm({
      title: `Offer ${model.name} to your group?`,
      body: 'Other computers in your group can then use this AI model. Only do this for a model you are allowed to share.',
      label: 'Offer this model',
      run: async () => {
        await act(`offer ${model.name}`, async () => {
          const result = await api.provideModel({
            model_name: model.name,
            enable: true,
            confirm_permission: true,
          })
          return (
            restartNotice(result.restart_required) ??
            `${model.name} is now offered to your group.`
          )
        })
      },
    })
  }

  // LUCID can use a model that already sits in an Ollama or LM Studio folder
  // without copying it again: `/provide` imports the file it found there.
  const takeModelFromFolder = (model: LucidModel, source: 'ollama' | 'lmstudio') => {
    const place = source === 'ollama' ? 'Ollama' : 'LM Studio'
    setConfirm({
      title: `Use ${model.name} from ${place}?`,
      body: `LUCID will use the copy already in your ${place} folder and offer it to your group. Nothing is downloaded.`,
      label:
        source === 'ollama'
          ? t('models.useFromOllama')
          : t('models.useFromLmStudio'),
      run: async () => {
        await act(`use ${model.name} from ${place}`, async () => {
          const result = await api.provideModel({
            model_name: model.name,
            enable: true,
            confirm_permission: true,
            local_path: model.local_path ?? undefined,
          })
          return (
            restartNotice(result.restart_required) ??
            `${model.name} is ready to use from ${place}.`
          )
        })
      },
    })
  }

  const addFolder = () => {
    const problem = validateFolderPath(folderPath)
    if (problem) {
      setMessage(problem)
      return
    }
    void act('add folder', async () => {
      const result = await api.modelFolder('add', folderPath.trim())
      setFolderPath('')
      return result.model_dirs?.length
        ? `Folder added. TownCompute can now use ${result.model_dirs.length} folder${result.model_dirs.length === 1 ? '' : 's'}.`
        : 'Folder added.'
    })
  }

  const removePeer = (peer: LucidPeer) =>
    setConfirm({
      title: `Remove ${peerLabel(peer)}?`,
      body: 'It leaves your group now. It needs a new join code to come back. Join codes that nobody used yet stop working.',
      label: 'Remove this computer',
      run: async () => {
        await act('remove computer', async () => {
          await api.removePeer(peer.peer_id)
          return `${peerLabel(peer)} is no longer in your group.`
        })
      },
    })

  const saveNickname = (peer: LucidPeer) => {
    const draft = nicknameDrafts[peer.peer_id] ?? peer.nickname ?? ''
    const problem = validateNickname(draft)
    if (problem) {
      setMessage(problem)
      return
    }
    void act('rename computer', async () => {
      await api.setPeerNickname(peer.peer_id, draft.trim())
      return `This computer is now called “${draft.trim()}”.`
    })
  }

  const invite = () =>
    act('invite a computer', async () => {
      const result = await api.createInvitation(900)
      setInvitation(result)
      return 'Invitation ready. Copy the code to the other computer.'
    })

  const join = () =>
    act('join another group', async () => {
      const result = await api.joinCircle(joinCode.trim())
      setJoinResult(
        [result.message ?? '', result.state ? plainState(result.state) : '']
          .filter(Boolean)
          .join(' ') || 'Asked to join.',
      )
      setJoinCode('')
      return ''
    })

  /** A participant's checkbox and memory, before staff touch them. */
  const defaultPeerValue = (peerId: string) => {
    const isLocal = peerId === cluster?.local_node?.peer_id
    return {
      checked: isLocal,
      gb: isLocal ? bytesToGb(cluster?.local_node?.available_memory_bytes) || '8' : '8',
    }
  }

  const startPlan = () => {
    if (!cluster || !ok) return
    const chosen = participantIds
      .map((peerId) => [peerId, planPeers[peerId] ?? defaultPeerValue(peerId)] as const)
      .filter(([, value]) => value.checked)
    if (chosen.length < 2) {
      setMessage('Choose at least two computers to split the model across.')
      return
    }
    const peers: { peer_id: string; available_memory_bytes: number; backend?: string }[] = []
    for (const [peerId, value] of chosen) {
      const bytesValue = gbToBytes(value.gb)
      if (bytesValue === undefined || bytesValue === null) {
        setMessage('Type how much memory each chosen computer can lend, in whole GB.')
        return
      }
      const backend =
        peerId === cluster.local_node?.peer_id ? cluster.local_node?.backend : undefined
      peers.push({ peer_id: peerId, available_memory_bytes: bytesValue, backend })
    }
    const model = ok.models.find((row) => row.id === (planModel || ok.models[0]?.id))
    void act('plan a split', async () => {
      const result = await api.planCluster({
        model_name: model?.name ?? planModel,
        size_bytes: model?.size_bytes ?? undefined,
        peers,
      })
      // The computer leading the split only polls helpers listed here, so
      // record the chosen ones (not this computer).
      const helpers = peers
        .map((peer) => peer.peer_id)
        .filter((peerId) => peerId !== cluster.local_node?.peer_id)
      await api.saveLucidSettings({ cluster_rpc_peers: helpers })
      setPlan(result)
      return `Plan ready. It needs ${bytes(result.required_memory_bytes)} of memory in total.`
    })
  }

  const runPlan = () => {
    if (!plan) return
    setConfirm({
      title: 'Run this plan across the computers?',
      body: 'The computers in the plan will work together on this text. Only do this when you are ready for them to share the work.',
      label: 'Run the plan',
      run: async () => {
        await act('run the plan', async () => {
          const result = await api.executeCluster({ signed_plan: plan.signed_plan, input: runInput })
          let output = ''
          const encoded = result.output_base64
          if (typeof encoded === 'string') {
            try {
              output = atob(encoded)
            } catch {
              output = ''
            }
          }
          return output
            ? `The plan ran. Answer: ${output}`
            : 'The plan ran across the computers.'
        })
      },
    })
  }

  const bigModels = bigModelRows(ok?.models ?? [])
  const onThisComputer =
    ok?.models.filter(
      (model) => model.on_this_computer && model.engine !== 'strata',
    ) ?? []
  const { all: starters } = starterModels(ok?.starter_models ?? [], ok?.models ?? [])
  const elsewhere =
    ok?.models.filter((model) => !model.on_this_computer && model.fits_hardware) ?? []
  const progressPercent = downloadPercent(progress)
  const downloading =
    progress?.state === 'downloading' ||
    (downStarting !== null &&
      progress?.state !== 'done' &&
      progress?.state !== 'failed')

  const modelChoices = ok?.models ?? []
  const localNode = cluster?.local_node ?? null
  const participantIds = [
    ...(localNode ? [localNode.peer_id] : []),
    ...(cluster?.connected_peers ?? [])
      .map((peer) => peer.peer_id)
      .filter((peerId) => peerId !== localNode?.peer_id),
  ]

  return (
    <section className="stack">
      <PageHead
        title="Your computers"
        intro="See the computers that run AI here, decide what is shared with your group, and keep the AI engine in good shape."
        actions={
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => reload()}
          >
            Refresh
          </button>
        }
      />
      {error ? <p className="error-text" role="alert">{error}</p> : null}
      {loading && !data ? <p className="muted">Loading…</p> : null}
      {message ? (
        <p className="small" role="status" data-testid="lucid-message">
          {message}
        </p>
      ) : null}

      {overview && !overview.reachable ? (
        <div className="notice notice-danger" role="alert">
          <strong>The AI service on this computer is not answering.</strong>
          <p>
            Try restarting this computer. If it still does not answer, restart
            the TownCompute service.
          </p>
        </div>
      ) : null}

      {ok?.notice ? (
        <div className="notice notice-danger" role="alert" data-testid="engine-notice">
          <p>{ok.notice}</p>
        </div>
      ) : null}

      {ok && settings ? (
        <>
          {/* 1. This computer */}
          <div className="card machine-card">
            <div className="settings-head">
              <h2>{ok.this_machine.name}</h2>
              <p className="muted">This computer</p>
            </div>
            <dl className="machine-facts">
              <div>
                <dt>Graphics</dt>
                <dd>{ok.this_machine.gpu_name ?? 'No graphics card found'}</dd>
              </div>
              <div>
                <dt>Memory</dt>
                <dd>
                  {bytes(ok.this_machine.memory_free_bytes)} free of{' '}
                  {bytes(ok.this_machine.memory_total_bytes)}
                </dd>
              </div>
              <div>
                <dt>
                  Free disk space
                  {lucidDisk ? ` on ${lucidDisk}` : ''}
                </dt>
                <dd>{bytes(ok.this_machine.disk_free_bytes)}</dd>
              </div>
              <div>
                <dt>Right now</dt>
                <dd>
                  <Pill tone={ok.this_machine.busy ? 'warn' : 'ready'}>
                    {ok.this_machine.busy ? 'Busy' : 'Idle'}
                  </Pill>{' '}
                  <span className="muted small">
                    {ok.this_machine.queued === 1
                      ? '1 person waiting'
                      : `${ok.this_machine.queued} people waiting`}
                  </span>
                </dd>
              </div>
            </dl>
            {ok.this_machine.paused_reason ? (
              <p className="small muted">Paused: {ok.this_machine.paused_reason}</p>
            ) : null}
            {hardware?.present && hardware.check ? (
              <div className="hardware-check" data-testid="hardware-check">
                <h3>Installer hardware check</h3>
                <p className="small muted">
                  {hardware.check.role ? `${hardware.check.role}. ` : ''}
                  {hardware.check.generated_at
                    ? `Checked ${when(hardware.check.generated_at)}.`
                    : ''}
                </p>
                {hardware.check.advice && hardware.check.advice.length > 0 ? (
                  <ul className="small">
                    {hardware.check.advice.map((line) => (
                      <li key={line}>{line}</li>
                    ))}
                  </ul>
                ) : null}
              </div>
            ) : null}
            {hardware && !hardware.present && hardware.message ? (
              <p className="muted small" data-testid="hardware-check-missing">
                {hardware.message}
              </p>
            ) : null}
          </div>

          {/* AI engines */}
          <div className="card" data-testid="ai-engines">
            <div className="settings-head">
              <h2>AI engines</h2>
              <p className="muted">
                The programs that answer chats on the computers here.
              </p>
            </div>
            <ul className="model-list">
              <li className="model-row" data-testid="engine-lucid">
                <span className="model-name">
                  <strong>{own ? 'TownCompute engine' : 'LUCID'}</strong>
                  <span className="muted small">
                    Answers chats on your own computers.
                  </span>
                </span>
                <Pill tone={overview?.reachable ? 'ready' : 'off'}>
                  {overview?.reachable ? 'Running' : 'Not running'}
                </Pill>
              </li>
              <li className="model-row" data-testid="engine-strata">
                <span className="model-name">
                  <strong>Strata</strong>
                  <span className="muted small">
                    {engineHelp(strata, strataStatus)}
                  </span>
                </span>
                <Pill tone={strataStatus?.running ? 'ready' : 'off'}>
                  {engineLine(strata, strataStatus)}
                </Pill>
              </li>
            </ul>
            {strata?.enabled && !strataStatus?.running ? (
              <p className="muted small">
                Start Strata on this computer, then press Check again.
              </p>
            ) : null}
            <div className="btn-row">
              <button
                type="button"
                className="btn btn-secondary btn-sm"
                disabled={checkingStrata || !strata?.enabled}
                onClick={() => {
                  setCheckingStrata(true)
                  api
                    .checkStrata()
                    .then(setCheckedStatus)
                    .catch((cause: unknown) =>
                      setCheckedStatus({
                        running: false,
                        model: null,
                        models: [],
                        error:
                          cause instanceof Error
                            ? cause.message
                            : 'Strata could not be reached',
                      }),
                    )
                    .finally(() => setCheckingStrata(false))
                }}
                data-testid="strata-check-again"
              >
                {checkingStrata ? 'Checking…' : 'Check again'}
              </button>
            </div>
          </div>

          {/* Sharing rules */}
          <div className="card" data-testid="sharing-rules">
            <div className="settings-head">
              <h2>Sharing rules</h2>
              <p className="muted">
                These decide when this computer helps other people and your
                group, and when it rests.
              </p>
            </div>
            <label className="switch-row">
              <input
                type="checkbox"
                checked={pauseDraft ?? settings.manual_pause}
                disabled={!isAdmin || busy !== null}
                onChange={(event) => {
                  const paused = event.target.checked
                  setPauseDraft(paused)
                  void saveSettings(
                    { manual_pause: paused },
                    paused ? 'pause sharing' : 'resume sharing',
                  ).then((saved) => {
                    if (!saved) setPauseDraft(null)
                  })
                }}
                data-testid="pause-sharing"
              />
              <span>
                <strong>Pause sharing now</strong>
                <span className="muted small">
                  {' '}
                  Stop helping anyone until you switch this back on.
                </span>
              </span>
            </label>
            {settings.paused_reason ? (
              <p className="small muted">Paused: {settings.paused_reason}</p>
            ) : null}

            <label className="check-row">
              <input
                type="checkbox"
                checked={autoBattery ?? settings.auto_pause_on_battery}
                disabled={!isAdmin}
                onChange={(event) => setAutoBattery(event.target.checked)}
                data-testid="pause-on-battery"
              />
              <span>Pause when this computer is on battery</span>
            </label>
            <label className="field">
              <span>Heat limit (°C, blank for none)</span>
              <input
                type="number"
                min={40}
                max={105}
                value={thermalDraft ?? settings.thermal_limit_c?.toString() ?? ''}
                disabled={!isAdmin}
                onChange={(event) => setThermalDraft(event.target.value)}
                data-testid="thermal-limit"
              />
              <span className="field-help">
                This computer stops helping when it gets this hot. Leave it
                blank for no limit.
              </span>
            </label>
            {own ? null : (
              <label className="check-row">
                <input
                  type="checkbox"
                  checked={serveContent ?? settings.serve_model_content}
                  disabled={!isAdmin}
                  onChange={(event) => setServeContent(event.target.checked)}
                  data-testid="serve-content"
                />
                <span>Serve model files to your group</span>
              </label>
            )}
            <div data-testid="allowed-models">
              <h3>{t('machines.allowedTitle')}</h3>
              <p className="muted small">{t('machines.allowedHelp')}</p>
              {onThisComputer.length === 0 ? (
                <p className="muted small">{t('machines.allowedEmpty')}</p>
              ) : (
                onThisComputer.map((model) => (
                  <label className="check-row" key={model.id}>
                    <input
                      type="checkbox"
                      checked={model.provided}
                      disabled={!isAdmin || busy !== null}
                      onChange={() => toggleProvide(model)}
                      data-testid={`allow-model-${model.id}`}
                    />
                    <span>{model.name}</span>
                  </label>
                ))
              )}
            </div>
            <p className="muted small">
              Jobs from other computers at once: {settings.max_concurrent_remote_jobs ?? 'not reported'}.
              This is set by the AI engine, not here.
            </p>
            {isAdmin ? (
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={busy !== null}
                onClick={() => {
                  const problem = validateThermalLimit(thermalDraft ?? '')
                  if (problem) {
                    setMessage(problem)
                    return
                  }
                  const limit = (thermalDraft ?? '').trim()
                  void saveSettings(
                    {
                      auto_pause_on_battery: autoBattery ?? settings.auto_pause_on_battery,
                      thermal_limit_c: limit === '' ? null : Number(limit),
                      ...(own
                        ? {}
                        : {
                            serve_model_content:
                              serveContent ?? settings.serve_model_content,
                          }),
                    },
                    'save sharing rules',
                  )
                }}
                data-testid="save-sharing"
              >
                Save sharing rules
              </button>
            ) : (
              <p className="muted small">Only an admin can change these rules.</p>
            )}
          </div>

          {/* 2. Computers on your network */}
          <div className="card" data-testid="network-computers">
            <div className="settings-head">
              <h2>Computers on your network</h2>
              <p className="muted">
                {ok.peer_count === 1
                  ? '1 other computer found.'
                  : `${ok.peer_count} other computers found.`}{' '}
                Joining a group happens by invitation.
              </p>
            </div>
            {ok.peers.length === 0 ? (
              <p className="muted">No other computers found yet.</p>
            ) : (
              <ul className="model-list" data-testid="peer-list">
                {ok.peers.map((peer) => (
                  <li className="model-row" key={peer.peer_id}>
                    <span className="model-name">
                      <strong>{peerLabel(peer)}</strong>
                      <span className="muted small">
                        {own
                          ? `${helperName(peer.peer_id)} · ${peer.path ? 'connected' : 'not connected'}`
                          : (peer.path ?? 'unknown connection')}
                        {peer.nickname ? '' : ' · still needs a name'}
                      </span>
                      {peer.authorized ? (
                        <span className="muted small" data-testid="peer-offers">
                          {offersText(peer)}
                        </span>
                      ) : null}
                      {peer.authorized ? (
                        <span className="muted small" data-testid="peer-version">
                          {versionText(peer)}
                        </span>
                      ) : null}
                    </span>
                    <Pill tone={peer.authorized ? 'ready' : 'off'}>
                      {peer.authorized ? 'In your group' : 'Not in your group'}
                    </Pill>
                    {isAdmin ? (
                      <span className="btn-row">
                        <input
                          aria-label={`Name for ${peerLabel(peer)}`}
                          placeholder="Name this computer"
                          value={nicknameDrafts[peer.peer_id] ?? peer.nickname ?? ''}
                          onChange={(event) =>
                            setNicknameDrafts({
                              ...nicknameDrafts,
                              [peer.peer_id]: event.target.value,
                            })
                          }
                          className="input-inline"
                        />
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busy !== null}
                          onClick={() => saveNickname(peer)}
                        >
                          Save name
                        </button>
                        {own ? (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            aria-label={`Remove ${peerLabel(peer)}`}
                            disabled={busy !== null}
                            onClick={() => removePeer(peer)}
                            data-testid="remove-computer"
                          >
                            Remove
                          </button>
                        ) : null}
                      </span>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}

            {isAdmin ? (
              <div className="btn-row">
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy !== null}
                  onClick={() => void invite()}
                  data-testid="invite-computer"
                >
                  Invite a computer
                </button>
              </div>
            ) : null}

            {invitation ? (
              <div className="invite-box" data-testid="invitation-code">
                <p className="small">
                  Copy this code to the other computer and run the join command
                  there with it (or paste it into the installer). It joins that
                  computer to this hub, lets this hub use its models, and makes
                  it offer its own. Anyone with it can join, so share it only
                  with the person at that computer.
                </p>
                <div className="btn-row">
                  <input
                    readOnly
                    value={joinCodeFor(invitation)}
                    aria-label="Join code"
                    data-testid="join-code-value"
                  />
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={() => {
                      void navigator.clipboard?.writeText(joinCodeFor(invitation))
                      setMessage('Join code copied. The other computer joins with it.')
                    }}
                  >
                    Copy
                  </button>
                </div>
                <p className="muted small">{expiryText(invitation.expires_at)}</p>
              </div>
            ) : null}

            {own ? null : (
            <div className="invite-box">
              <label className="field">
                <span>Join another group</span>
                <textarea
                  rows={2}
                  placeholder="Paste the lucid://join/... code here"
                  value={joinCode}
                  disabled={!isAdmin}
                  onChange={(event) => setJoinCode(event.target.value)}
                  data-testid="join-code"
                />
              </label>
              {isAdmin ? (
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busy !== null || joinCode.trim() === ''}
                  onClick={() => void join()}
                  data-testid="join-circle"
                >
                  Join with this code
                </button>
              ) : null}
              {joinResult ? (
                <p className="small" role="status">
                  {joinResult}
                </p>
              ) : null}
            </div>
            )}
          </div>

          {/* 3. Models */}
          <div className="card" data-testid="models-card">
            <div className="settings-head">
              <h2>AI models</h2>
              <p className="muted">
                Members use the model marked “In use for members”. Models
                offered to your group can also run on other computers.
              </p>
            </div>

            {bigModels.length > 0 ? (
              <>
                <h3>Big models (Strata)</h3>
                <ul className="model-list" data-testid="strata-models">
                  {bigModels.map((model) => (
                    <li className="model-row" key={model.id}>
                      <span className="model-name">
                        <strong>{model.name}</strong>
                        <span className="muted small">
                          Big model (Strata) · answered by the Strata engine
                        </span>
                      </span>
                      {model.in_use_for_members ? (
                        <Pill tone="ready">In use for members</Pill>
                      ) : isAdmin ? (
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busy !== null}
                          onClick={() => void chooseForMembers(model.id)}
                        >
                          Use for members
                        </button>
                      ) : null}
                    </li>
                  ))}
                </ul>
              </>
            ) : null}

            <h3>On this computer</h3>
            {onThisComputer.length === 0 ? (
              <p className="muted">No AI models are on this computer yet.</p>
            ) : (
              <ul className="model-list" data-testid="models-on-device">
                {onThisComputer.map((model) => {
                  // A model still sitting in an Ollama or LM Studio folder is
                  // labelled with where it was found instead of a download.
                  const diskSource = onDiskSource(model)
                  return (
                    <li className="model-row" key={model.id}>
                      <span className="model-name">
                        <strong>{model.name}</strong>
                        <span className="muted small">
                          {bytes(model.size_bytes)}
                          {diskSource
                            ? ` · found in ${diskSource === 'ollama' ? 'Ollama' : 'LM Studio'}`
                            : model.source
                              ? ` · ${model.source}`
                              : ''}
                          {own && cannotRun(model) ? ` · ${cannotRun(model)}` : ''}
                        </span>
                      </span>
                      <span className="btn-row">
                        {model.provided ? <Pill tone="ready">Offered to your group</Pill> : null}
                        {model.in_use_for_members ? (
                          <Pill tone="ready">In use for members</Pill>
                        ) : isAdmin && !diskSource ? (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={busy !== null}
                            onClick={() => void chooseForMembers(model.id)}
                          >
                            Use for members
                          </button>
                        ) : null}
                        {isAdmin && diskSource ? (
                          <button
                            type="button"
                            className="btn btn-primary btn-sm"
                            disabled={busy !== null}
                            onClick={() => takeModelFromFolder(model, diskSource)}
                          >
                            {diskSource === 'ollama'
                              ? t('models.useFromOllama')
                              : t('models.useFromLmStudio')}
                          </button>
                        ) : isAdmin && !(own && model.source === 'network') ? (
                          <button
                            type="button"
                            className="btn btn-secondary btn-sm"
                            disabled={busy !== null}
                            onClick={() => toggleProvide(model)}
                          >
                            {model.provided ? 'Stop offering' : 'Offer to your group'}
                          </button>
                        ) : null}
                      </span>
                    </li>
                  )
                })}
              </ul>
            )}

            <h3>Starter models</h3>
            {starters.length === 0 ? (
              <p className="muted">No starter models are listed.</p>
            ) : (
              <ul className="model-list" data-testid="starter-models">
                {starters.map((starter) => (
                  <li className="model-row" key={starter.name}>
                    <span className="model-name">
                      <strong>{starter.label}</strong>
                      <span className="muted small">
                        {bytes(starter.size_bytes)} · {starter.license}
                      </span>
                      <span className="muted small">{starter.speed_quality}</span>
                      {starter.recommended ? (
                        <Pill tone="ready">{t('models.recommended')}</Pill>
                      ) : null}
                    </span>
                    {starter.downloaded ? (
                      <Pill tone="ready">{t('models.downloaded')}</Pill>
                    ) : isAdmin ? (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={downloading}
                        onClick={() => download(starter.name)}
                      >
                        {t('models.download')}
                      </button>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}

            <h3>Found elsewhere</h3>
            {elsewhere.length === 0 ? (
              <p className="muted">
                Every AI model that fits is already on this computer.
              </p>
            ) : (
              <ul className="model-list" data-testid="models-to-download">
                {elsewhere.map((model) => (
                  <li className="model-row" key={model.id}>
                    <span className="model-name">
                      <strong>{model.name}</strong>
                      <span className="muted small">
                        {bytes(model.size_bytes)}
                        {model.source ? ` · ${model.source}` : ''}
                      </span>
                    </span>
                    {isAdmin ? (
                      <button
                        type="button"
                        className="btn btn-primary btn-sm"
                        disabled={downloading}
                        onClick={() => download(model.id)}
                      >
                        Download
                      </button>
                    ) : null}
                  </li>
                ))}
              </ul>
            )}
            {downloading ? (
              <div className="download-status">
                <p>
                  {t('models.downloading', {
                    model: progress?.model ?? downStarting ?? 'the AI model',
                  })}
                </p>
                <progress
                  className="model-progress"
                  data-testid="download-progress"
                  value={progress?.bytes_done ?? 0}
                  max={progress?.bytes_total ?? undefined}
                  aria-label={t('models.downloading', {
                    model: progress?.model ?? downStarting ?? 'the AI model',
                  })}
                />
                <p className="small muted">
                  {bytes(progress?.bytes_done ?? 0)}
                  {progress?.bytes_total ? ` of ${bytes(progress.bytes_total)}` : ''}
                  {progressPercent !== null ? ` · ${progressPercent}%` : ''}
                </p>
              </div>
            ) : null}
            {progress?.state === 'done' ? (
              <p className="small muted">{t('models.ready')}</p>
            ) : null}
            {progress?.state === 'failed' ? (
              <p className="error-text" role="alert">
                {t('models.failed', {
                  message: progress.message ?? 'The download did not finish.',
                })}
              </p>
            ) : null}

            <h3>Model folders</h3>
            <p className="muted small">
              Use AI model files that are already in a folder on this computer.
              {own
                ? ' For Ollama, add its “.ollama/models” folder. For LM Studio, add its “.lmstudio/models” folder.'
                : ''}
            </p>
            {ok.model_dirs.length > 0 ? (
              <ul className="model-list" data-testid="model-folders">
                {ok.model_dirs.map((dir) => (
                  <li className="model-row" key={dir}>
                    <span className="model-name">
                      <strong>{dir}</strong>
                    </span>
                    {isAdmin ? (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        disabled={busy !== null}
                        onClick={() =>
                          setConfirm({
                            title: `Remove ${dir}?`,
                            body: 'Models in this folder will no longer be found here. The files themselves are not deleted.',
                            label: 'Remove folder',
                            run: async () => {
                              await act('remove folder', async () => {
                                await api.modelFolder('remove', dir)
                                return 'Folder removed.'
                              })
                            },
                          })
                        }
                      >
                        Remove
                      </button>
                    ) : null}
                  </li>
                ))}
              </ul>
            ) : (
              <p className="muted">No folders added yet.</p>
            )}
            {isAdmin ? (
              <div className="btn-row">
                <input
                  aria-label="Model folder path"
                  placeholder="Folder path, for example D:\models"
                  value={folderPath}
                  onChange={(event) => setFolderPath(event.target.value)}
                  data-testid="folder-path"
                />
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busy !== null}
                  onClick={addFolder}
                  data-testid="add-folder"
                >
                  Add folder
                </button>
              </div>
            ) : null}
          </div>

          {/* 4. Big models across computers */}
          {own ? null : (
          <div className="card" data-testid="big-models">
            <div className="settings-head">
              <h2>Big models across computers</h2>
              <p className="muted">
                Split one large AI model across several computers so it can run
                even when it does not fit on one.
              </p>
            </div>
            <details className="details">
              <summary>Advanced</summary>
            {!settings.cluster_enabled ? (
              <>
                <p className="muted">
                  Splitting big models is turned off on this computer.
                </p>
                {isAdmin ? (
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    disabled={busy !== null}
                    onClick={() =>
                      setConfirm({
                        title: 'Turn on big models across computers?',
                        body: 'This lets this computer share parts of a large AI model with the computers in your group. A restart is needed afterwards.',
                        label: 'Turn it on',
                        run: async () => {
                          await saveSettings(
                            { cluster_enabled: true, cluster_auto_split: true },
                            'turn on big models',
                          )
                          // LUCID only plans slices after it restarts.
                          await api.restartLucid()
                        },
                      })
                    }
                    data-testid="enable-cluster"
                  >
                    Turn on big models
                  </button>
                ) : null}
              </>
            ) : (
              <>
                {cluster ? (
                  <>
                    <p className="muted small">
                      {cluster.cluster_auto_split
                        ? 'This computer chooses the split automatically.'
                        : 'This computer uses a fixed split.'}
                    </p>
                    <h3>Parts ready</h3>
                    {cluster.quorum.length === 0 ? (
                      <p className="muted">No model is split right now.</p>
                    ) : (
                      <ul className="model-list" data-testid="quorum-list">
                        {cluster.quorum.map((row) => (
                          <QuorumRow key={row.model} quorum={row} />
                        ))}
                      </ul>
                    )}
                    {isAdmin ? (
                      <div className="btn-row">
                        <button
                          type="button"
                          className="btn btn-secondary btn-sm"
                          disabled={busy !== null}
                          onClick={() =>
                            void act('rebalance', async () => {
                              await api.rebalanceCluster()
                              return 'Parts repacked onto the best computers.'
                            })
                          }
                          data-testid="rebalance"
                        >
                          Repack parts
                        </button>
                      </div>
                    ) : null}

                    <label className="field">
                      <span>Memory helpers may lend (GB, blank for automatic)</span>
                      <input
                        type="number"
                        min={1}
                        value={
                          helperDraft ?? bytesToGb(settings.cluster_helper_budget_bytes)
                        }
                        disabled={!isAdmin}
                        onChange={(event) => setHelperDraft(event.target.value)}
                        data-testid="helper-budget"
                      />
                    </label>
                    {isAdmin ? (
                      <button
                        type="button"
                        className="btn btn-secondary btn-sm"
                        disabled={busy !== null}
                        onClick={() => {
                          const bytesValue = gbToBytes(helperDraft ?? '')
                          if (bytesValue === undefined) {
                            setMessage('Type a whole number of GB, or leave it blank.')
                            return
                          }
                          void saveSettings(
                            { cluster_helper_budget_bytes: bytesValue },
                            'save helper memory',
                          )
                        }}
                      >
                        Save helper memory
                      </button>
                    ) : null}

                    <h3>Plan a split</h3>
                    <label className="field">
                      <span>Model</span>
                      <select
                        value={planModel || modelChoices[0]?.id || ''}
                        disabled={!isAdmin}
                        onChange={(event) => setPlanModel(event.target.value)}
                        data-testid="plan-model"
                      >
                        {modelChoices.map((model) => (
                          <option key={model.id} value={model.id}>
                            {model.name}
                          </option>
                        ))}
                      </select>
                    </label>
                    <ul className="model-list" data-testid="plan-computers">
                      {participantIds.map((peerId) => {
                        const value = planPeers[peerId] ?? defaultPeerValue(peerId)
                        const isLocal = peerId === localNode?.peer_id
                        return (
                          <li className="model-row" key={peerId}>
                            <label className="switch-row">
                              <input
                                type="checkbox"
                                checked={value.checked}
                                disabled={!isAdmin}
                                onChange={(event) =>
                                  setPlanPeers({
                                    ...planPeers,
                                    [peerId]: { ...value, checked: event.target.checked },
                                  })
                                }
                              />
                              <span>
                                <strong>
                                  {isLocal
                                    ? `${localNode?.device_name ?? 'This computer'} (this computer)`
                                    : peerId.slice(0, 12) + '…'}
                                </strong>
                              </span>
                            </label>
                            <input
                              type="number"
                              min={1}
                              aria-label={`Memory in GB for ${peerId}`}
                              value={value.gb}
                              disabled={!isAdmin}
                              onChange={(event) =>
                                setPlanPeers({
                                  ...planPeers,
                                  [peerId]: { ...value, gb: event.target.value },
                                })
                              }
                              className="input-inline"
                            />
                          </li>
                        )
                      })}
                    </ul>
                    {isAdmin ? (
                      <div className="btn-row">
                        <button
                          type="button"
                          className="btn btn-primary btn-sm"
                          disabled={busy !== null}
                          onClick={startPlan}
                          data-testid="plan-split"
                        >
                          Plan this split
                        </button>
                      </div>
                    ) : null}
                    {plan ? (
                      <div className="invite-box" data-testid="plan-result">
                        <p className="small">
                          This plan needs {bytes(plan.required_memory_bytes)} of memory
                          in total.
                        </p>
                        <label className="field">
                          <span>Text to run across the computers</span>
                          <textarea
                            rows={2}
                            value={runInput}
                            disabled={!isAdmin}
                            onChange={(event) => setRunInput(event.target.value)}
                            data-testid="run-input"
                          />
                        </label>
                        {isAdmin ? (
                          <button
                            type="button"
                            className="btn btn-primary btn-sm"
                            disabled={busy !== null || runInput.trim() === ''}
                            onClick={runPlan}
                            data-testid="run-plan"
                          >
                            Run this plan
                          </button>
                        ) : null}
                      </div>
                    ) : null}
                  </>
                ) : (
                  <p className="muted">The split status is not available right now.</p>
                )}
              </>
            )}
            </details>
          </div>

          )}

          {/* 5. AI engine */}
          <div className="card" data-testid="ai-engine">
            <div className="settings-head">
              <h2>AI engine</h2>
              <p className="muted">
                The program that runs AI models on this computer.
              </p>
            </div>
            <details className="details">
              <summary>Advanced</summary>
            <p className="small">
              Engine:{' '}
              <Pill tone={stateTone(ok.runtime.runtime?.status)}>
                {plainState(ok.runtime.runtime?.status)}
              </Pill>
            </p>
            {ok.probe?.discovered_models ? (
              <p className="muted small">
                {ok.probe.discovered_models.length === 1
                  ? '1 model file found on this computer.'
                  : `${ok.probe.discovered_models.length} model files found on this computer.`}
              </p>
            ) : null}
            {isAdmin ? (
              <div className="btn-row">
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busy !== null}
                  onClick={() =>
                    void act('check hardware', async () => {
                      const probe = await api.refreshProbe()
                      const found = Array.isArray(probe.discovered_models)
                        ? probe.discovered_models.length
                        : 0
                      return `Hardware checked. ${found} model file${found === 1 ? '' : 's'} found on disk.`
                    })
                  }
                  data-testid="check-hardware"
                >
                  Check hardware again
                </button>
                {own ? null : (
                <>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  disabled={busy !== null}
                  onClick={() =>
                    setConfirm({
                      title: 'Use the AI engine already on this computer?',
                      body: 'TownCompute will use the engine it found here instead of installing the pinned one.',
                      label: 'Use this engine',
                      run: async () => {
                        await act('use detected engine', async () => {
                          const result = await api.setupRuntime('pin_detected')
                          return (
                            (typeof result.detail === 'string' ? result.detail : null) ??
                            'The AI engine on this computer is now in use.'
                          )
                        })
                      },
                    })
                  }
                >
                  Use the detected engine
                </button>
                <button
                  type="button"
                  className="btn btn-primary btn-sm"
                  disabled={busy !== null}
                  onClick={() =>
                    setConfirm({
                      title: 'Install the pinned AI engine?',
                      body: 'This installs the exact AI engine version TownCompute expects. A restart may be needed afterwards.',
                      label: 'Install the pinned engine',
                      run: async () => {
                        await act('install pinned engine', async () => {
                          const result = await api.setupRuntime('download_pinned')
                          return (
                            restartNotice(result.restart_required) ??
                            (typeof result.detail === 'string'
                              ? result.detail
                              : 'The pinned AI engine is installed.')
                          )
                        })
                      },
                    })
                  }
                  data-testid="install-engine"
                >
                  Install the pinned engine
                </button>
                </>
                )}
              </div>
            ) : (
              <p className="muted small">Only an admin can change the AI engine.</p>
            )}
            </details>
          </div>
        </>
      ) : null}

      {confirm ? (
        <Modal
          title={confirm.title}
          onClose={() => setConfirm(null)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirm(null)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                data-testid="confirm-action"
                onClick={() => {
                  const run = confirm.run
                  setConfirm(null)
                  void run()
                }}
              >
                {confirm.label}
              </button>
            </>
          }
        >
          <p>{confirm.body}</p>
        </Modal>
      ) : null}
    </section>
  )
}
