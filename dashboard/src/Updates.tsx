import { useCallback, useEffect, useState, useSyncExternalStore } from 'react'
import { Link } from 'react-router-dom'
import { api } from './api'
import { useAuth } from './auth'
import {
  installProgressText,
  installWarning,
  lastCheckedText,
  updateEnded,
  updateNotice,
  updateStateText,
} from './updateHelpers'
import {
  onSharedUpdateStatus,
  sharedUpdateStatus,
  shareUpdateStatus,
} from './updateStatusStore'
import { Modal } from './ui'
import { useApiData } from './useApiData'
import type { UpdateStatus } from './types'

/** Settings > Updates. Admin-only screen (Settings is admin-only). */
export function UpdatesSection() {
  const load = useCallback(async () => {
    shareUpdateStatus(await api.updateStatus())
    return true
  }, [])
  const { data: loaded, error, loading } = useApiData(load)
  const status = useSyncExternalStore(onSharedUpdateStatus, sharedUpdateStatus)
  if (!loaded || !status) {
    return (
      <section className="card stack" aria-labelledby="updates-heading">
        <h2 id="updates-heading">Updates</h2>
        {error ? <p className="error-text" role="alert">{error}</p> : null}
        {loading ? <p className="muted">Loading…</p> : null}
      </section>
    )
  }
  return <UpdatesBody status={status} />
}

function UpdatesBody({ status }: { status: UpdateStatus }) {
  const [busy, setBusy] = useState<string | null>(null)
  const [note, setNote] = useState<string | null>(null)
  // After "Check for updates" the note repeats the state, always the latest one.
  const [checked, setChecked] = useState(false)
  const [formError, setFormError] = useState<string | null>(null)
  const [downloaded, setDownloaded] = useState(false)
  const [confirming, setConfirming] = useState(false)
  const [confirmingRollback, setConfirmingRollback] = useState(false)
  const [command, setCommand] = useState<string | null>(null)
  // Set after an update or "Go back" was started: the version that ran then.
  // The page asks every few seconds until the update ends or 30 minutes pass.
  const [watching, setWatching] = useState<{
    from: string
    byProgress: boolean
  } | null>(null)

  useEffect(() => {
    if (!watching) return
    let stopped = false
    const started = Date.now()
    const timer = setInterval(() => {
      void (async () => {
        try {
          const fresh = await api.updateStatus()
          if (stopped) return
          shareUpdateStatus(fresh)
          if (updateEnded(fresh, watching.from, watching.byProgress)) {
            // "TownCompute will stop" and the command to run are over now.
            const reported = installProgressText(fresh) !== null
            setNote(
              reported || fresh.current_version === watching.from
                ? null
                : `TownCompute now runs version ${fresh.current_version}.`,
            )
            setChecked(false)
            setCommand(null)
            setDownloaded(false)
            setWatching(null)
            return
          }
        } catch {
          // The hub restarts during an update; keep asking.
        }
        if (!stopped && Date.now() - started > 30 * 60 * 1000) {
          setNote('This page did not see the update finish in 30 minutes. Reload the page to look again.')
          setWatching(null)
        }
      })()
    }, 5000)
    return () => {
      stopped = true
      clearInterval(timer)
    }
  }, [watching])

  async function toggle(enabled: boolean) {
    if (busy) return
    setBusy('toggle')
    setFormError(null)
    try {
      shareUpdateStatus(await api.saveUpdateSettings(enabled))
      setNote(enabled ? 'TownCompute will check for updates once a day.' : 'The daily update check is off.')
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'The setting could not be saved')
    } finally {
      setBusy(null)
    }
  }

  async function check() {
    if (busy) return
    setBusy('check')
    setFormError(null)
    setNote(null)
    setChecked(false)
    try {
      await api.checkUpdates()
      shareUpdateStatus(await api.updateStatus())
      setChecked(true)
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'The update check did not finish')
    } finally {
      setBusy(null)
    }
  }

  async function download() {
    if (busy) return
    setBusy('download')
    setFormError(null)
    setNote(null)
    setCommand(null)
    try {
      const result = await api.downloadUpdate()
      setDownloaded(true)
      setNote(result.message)
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'The download did not finish')
    } finally {
      setBusy(null)
    }
  }

  async function install() {
    if (busy) return
    setBusy('install')
    setFormError(null)
    setConfirming(false)
    try {
      const result = await api.installUpdate()
      setNote(result.message)
      setCommand(result.command)
      setWatching({
        from: status.current_version,
        byProgress: result.state === 'started',
      })
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'The update could not be started')
    } finally {
      setBusy(null)
    }
  }

  async function revert() {
    if (busy) return
    setBusy('revert')
    setFormError(null)
    setConfirmingRollback(false)
    try {
      const result = await api.revertUpdate()
      setNote(result.message)
      setCommand(result.command)
      setWatching({ from: status.current_version, byProgress: false })
    } catch (cause) {
      setFormError(cause instanceof Error ? cause.message : 'Going back could not be started')
    } finally {
      setBusy(null)
    }
  }

  const shownNote = note ?? (checked ? updateStateText(status) : null)

  return (
    <section className="card stack" aria-labelledby="updates-heading" data-testid="updates-settings">
      <div>
        <h2 id="updates-heading">Updates</h2>
        <p className="muted small">
          TownCompute checks the project&apos;s release page. It never downloads
          or installs anything unless a staff admin presses the button.
        </p>
      </div>

      <p className="small" data-testid="update-state">
        <strong>{updateStateText(status)}</strong>
        {status.state === 'available' && status.notes_url ? (
          <>
            {' '}
            <a href={status.notes_url} target="_blank" rel="noreferrer">
              Release notes
            </a>
          </>
        ) : null}
        <br />
        <span className="muted">
          TownCompute {status.current_version} · {lastCheckedText(status.last_checked_at)}
        </span>
      </p>
      {status.message && status.state !== 'available' ? (
        <p className="muted small">{status.message}</p>
      ) : null}

      <label className="check-row">
        <input
          type="checkbox"
          checked={status.check_enabled}
          disabled={busy !== null}
          onChange={(event) => void toggle(event.target.checked)}
          data-testid="update-toggle"
        />
        <span>Check for updates once a day</span>
      </label>

      {formError ? <p className="form-error" role="alert">{formError}</p> : null}
      {shownNote ? (
        <p className="small" role="status" data-testid="update-note">
          {shownNote}
        </p>
      ) : null}
      {installProgressText(status) ? (
        <p
          className={status.install_progress?.state === 'failed' ? 'form-error' : 'small'}
          role={status.install_progress?.state === 'failed' ? 'alert' : 'status'}
          data-testid="update-progress"
        >
          {installProgressText(status)}
        </p>
      ) : null}
      {command ? (
        <pre className="code-block" data-testid="update-command">{command}</pre>
      ) : null}

      <div className="btn-row">
        <button
          type="button"
          className="btn btn-secondary"
          disabled={busy !== null}
          onClick={() => void check()}
          data-testid="update-check"
        >
          {busy === 'check' ? 'Checking…' : 'Check for updates'}
        </button>
        <button
          type="button"
          className="btn btn-secondary"
          disabled={busy !== null || status.state !== 'available'}
          onClick={() => void download()}
          data-testid="update-download"
        >
          {busy === 'download' ? 'Downloading…' : 'Download'}
        </button>
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy !== null || !downloaded}
          onClick={() => setConfirming(true)}
          data-testid="update-install"
        >
          Install update
        </button>
      </div>
      {!downloaded ? (
        <p className="muted small">Press Download first. The installer is checked before it is kept.</p>
      ) : null}

      {status.previous_version ? (
        status.rollback_supported ? (
          status.can_go_back ? (
            <div className="btn-row">
              <button
                type="button"
                className="btn btn-secondary"
                disabled={busy !== null}
                onClick={() => setConfirmingRollback(true)}
                data-testid="update-revert"
              >
                {busy === 'revert' ? 'Going back…' : `Go back to version ${status.previous_version}`}
              </button>
            </div>
          ) : null
        ) : (
          <p className="muted small">Going back is only available on Windows for now.</p>
        )
      ) : null}

      {confirmingRollback ? (
        <Modal
          title={`Go back to version ${status.previous_version}?`}
          onClose={() => setConfirmingRollback(false)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirmingRollback(false)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void revert()}
                data-testid="update-revert-confirm"
              >
                Go back now
              </button>
            </>
          }
        >
          <p>
            TownCompute will stop for a few minutes and go back to version{' '}
            {status.previous_version}. The database goes back to the backup taken before that
            update, so chats and other changes made since then are lost.
          </p>
        </Modal>
      ) : null}

      {confirming ? (
        <Modal
          title="Install the update?"
          onClose={() => setConfirming(false)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirming(false)}
              >
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void install()}
                data-testid="update-install-confirm"
              >
                Install now
              </button>
            </>
          }
        >
          <p>{installWarning()}</p>
        </Modal>
      ) : null}
    </section>
  )
}

/** The small "Update available" line, shown to admins only. */
export function UpdateNotice() {
  const { me } = useAuth()
  const admin = me?.staff_role === 'admin'
  const load = useCallback(async () => {
    if (admin) shareUpdateStatus(await api.updateStatus())
  }, [admin])
  const { reload } = useApiData(load)
  const status = useSyncExternalStore(onSharedUpdateStatus, sharedUpdateStatus)
  useEffect(() => {
    if (!admin) return
    const timer = setInterval(() => reload(), 60 * 60 * 1000)
    return () => clearInterval(timer)
  }, [admin, reload])
  const notice = admin && status ? updateNotice(status) : null
  if (!notice) return null
  return (
    <Link className="update-notice" to="/settings" data-testid="update-notice">
      {notice}
    </Link>
  )
}
