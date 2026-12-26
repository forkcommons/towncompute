import { useCallback, useEffect, useRef, useState } from 'react'
import type { ComponentType, FormEvent, ReactNode } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, ApiError, UnauthorizedError } from './api'
import { useAuth } from './auth'
import {
  checkLocalKey,
  forgetChatKey,
  lockWithCode,
  lockWithPassword,
  newChatKey,
  newRecoveryCode,
  openWithCode,
  openWithPassword,
  saveChatKey,
  saveNewChatKey,
  validCode,
  type ChatKey,
} from './chatLock'
import { LanguageSwitch, serviceErrorText, useT } from './i18n'
import type { ChatKeyView } from './types'
import { Modal } from './ui'

type Step =
  | { kind: 'loading' }
  | { kind: 'failed' }
  /** The hub's lock is not the one this browser's key opens. Nothing is sent. */
  | { kind: 'mismatch' }
  | { kind: 'password'; view: ChatKeyView }
  | { kind: 'show-code'; key: ChatKey; code: string; password: string }
  | { kind: 'code'; view: ChatKeyView; password: string }
  | { kind: 'ready'; key: ChatKey | null; canUnlock: boolean }

export interface ChatKeyState {
  key: ChatKey | null
  /** Staff only: older locked chats exist and are still closed. */
  canUnlock: boolean
  unlock: () => void
}

/** The step that follows once the right password is known. */
async function withPassword(
  personId: string,
  view: ChatKeyView,
  password: string,
): Promise<Step> {
  if (!view.public_key) {
    const key = await newChatKey()
    return { kind: 'show-code', key, code: await newRecoveryCode(), password }
  }
  const key = view.password_locked
    ? await openWithPassword(view.password_locked, password)
    : null
  // The password changed since this copy was locked.
  if (!key) return { kind: 'code', view, password }
  return opened(personId, view, key)
}

function opened(personId: string, view: ChatKeyView, key: ChatKey): Step {
  if (key.publicKey !== view.public_key) return { kind: 'mismatch' }
  saveChatKey(personId, key)
  return { kind: 'ready', key, canUnlock: false }
}

/**
 * Opens the lock on a member's or guest's saved chats before the chat page
 * shows. It makes the key the first time, opens it with the sign-in password
 * after that, and asks for the recovery code after a password reset.
 */
export function ChatKeyGate({
  page: Page,
}: {
  page: ComponentType<{ lock: ChatKeyState }>
}) {
  const { me, peekPassword, forgetPassword, expire, signOut } = useAuth()
  const { t } = useT()
  const navigate = useNavigate()
  const [step, setStep] = useState<Step>({ kind: 'loading' })
  const personId = me?.id ?? ''
  // Only the newest run may change the page.
  const run = useRef(0)

  const start = useCallback(
    async (unlockStaff: boolean) => {
      run.current += 1
      const mine = run.current
      const show = (next: Step) => {
        if (run.current === mine) setStep(next)
      }
      show({ kind: 'loading' })
      try {
        let view = await api.chatKey()
        if (!view.needed && view.locked_chats === 0) {
          // Staff, or an organization that keeps no history: nothing to lock.
          show({ kind: 'ready', key: null, canUnlock: false })
          return
        }
        let local = await checkLocalKey(personId, view)
        if (local.state === 'none' && !view.public_key && !view.has_password) {
          // A guest: no password and no code. The key stays in this browser.
          const key = await newChatKey()
          saveNewChatKey(personId, key)
          try {
            await api.createChatKey({ public_key: key.publicKey })
            saveChatKey(personId, key)
          } catch (cause) {
            // Another tab was faster; its key is the right one.
            if (!(cause instanceof ApiError && cause.code === 'chat_key_exists'))
              throw cause
          }
          view = await api.chatKey()
          local = await checkLocalKey(personId, view)
        }
        if (local.state === 'mismatch') {
          show({ kind: 'mismatch' })
          return
        }
        if (local.state === 'ok') {
          show({ kind: 'ready', key: local.key, canUnlock: false })
          return
        }
        if (!view.needed && !unlockStaff) {
          show({ kind: 'ready', key: null, canUnlock: true })
          return
        }
        if (!view.has_password) {
          show({ kind: 'code', view, password: '' })
          return
        }
        const password = peekPassword()
        if (password === null) {
          show({ kind: 'password', view })
          return
        }
        show(await withPassword(personId, view, password))
      } catch (cause) {
        if (cause instanceof UnauthorizedError) expire()
        else show({ kind: 'failed' })
      }
    },
    [personId, peekPassword, expire],
  )

  // The password is needed no longer than this.
  useEffect(() => {
    if (step.kind === 'ready') forgetPassword()
  }, [step.kind, forgetPassword])

  useEffect(() => {
    // Reading the key is an external request; the first step shows it.
    // oxlint-disable-next-line react/set-state-in-effect
    void start(false)
    return () => {
      run.current += 1
    }
  }, [start])

  if (step.kind === 'ready') {
    return (
      <Page
        lock={{
          key: step.key,
          canUnlock: step.canUnlock,
          unlock: () => void start(true),
        }}
      />
    )
  }

  if (step.kind === 'loading') {
    return (
      <Card>
        <p className="loading" role="status">
          {t('lock.opening')}
        </p>
      </Card>
    )
  }

  if (step.kind === 'failed') {
    return (
      <Card title={t('lock.failedTitle')}>
        <p className="form-error" role="alert">
          {t('lock.failed')}
        </p>
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => void start(false)}
        >
          {t('common.tryAgain')}
        </button>
      </Card>
    )
  }

  if (step.kind === 'mismatch') {
    return (
      <Card title={t('lock.mismatchTitle')}>
        <p className="form-error" role="alert">
          {t('lock.mismatch')}
        </p>
        {me?.role === 'guest' ? null : (
          <button
            type="button"
            className="btn btn-primary"
            onClick={() =>
              void signOut().then(() => navigate('/signin', { replace: true }))
            }
          >
            {t('chat.signOut')}
          </button>
        )}
      </Card>
    )
  }

  if (step.kind === 'password') {
    return (
      <AskPassword
        making={!step.view.public_key}
        onPassword={async (password) => {
          // A copy locked with this password opens whatever the hub says; it
          // is only asked when that fails, to tell a typing mistake from a
          // password that was changed.
          const copy = step.view.password_locked
          const key = copy ? await openWithPassword(copy, password) : null
          if (key) {
            setStep(opened(personId, step.view, key))
            return
          }
          await api.checkOwnPassword(password)
          setStep(
            step.view.public_key
              ? { kind: 'code', view: step.view, password }
              : await withPassword(personId, step.view, password),
          )
        }}
      />
    )
  }

  if (step.kind === 'show-code') {
    return (
      <ShowCode
        code={step.code}
        onSaved={async () => {
          const { key, code, password } = step
          saveNewChatKey(personId, key)
          try {
            await api.createChatKey({
              public_key: key.publicKey,
              password,
              password_locked: await lockWithPassword(key, password),
              recovery_locked: await lockWithCode(key, code),
            })
          } catch (cause) {
            // Another tab or device made the key first; use that one.
            if (cause instanceof ApiError && cause.code === 'chat_key_exists') {
              await start(true)
              return
            }
            throw cause
          }
          saveChatKey(personId, key)
          setStep({ kind: 'ready', key, canUnlock: false })
        }}
      />
    )
  }

  return (
    <AskCode
      guest={!step.view.has_password}
      onCode={async (code) => {
        const copy = step.view.recovery_locked
        const key = copy ? await openWithCode(copy, code) : null
        if (!key) return false
        if (key.publicKey !== step.view.public_key) {
          setStep({ kind: 'mismatch' })
          return true
        }
        await api.relockChatKey({
          password: step.password,
          public_key: key.publicKey,
          password_locked: await lockWithPassword(key, step.password),
        })
        setStep(opened(personId, step.view, key))
        return true
      }}
      onStartOver={async () => {
        await api.startOverChatKey()
        forgetChatKey(personId)
        if (step.view.needed && step.view.has_password) {
          setStep(
            await withPassword(
              personId,
              { ...step.view, public_key: null },
              step.password,
            ),
          )
        } else {
          await start(false)
        }
      }}
    />
  )
}

function Card({ title, children }: { title?: string; children: ReactNode }) {
  return (
    <main className="auth-screen">
      <div className="auth-card auth-card-lang stack">
        <LanguageSwitch />
        {title ? <h1>{title}</h1> : null}
        {children}
      </div>
    </main>
  )
}

/** Let the page paint "working" before the slow password step blocks it. */
function nextPaint(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 30))
}

function AskPassword({
  making,
  onPassword,
}: {
  making: boolean
  onPassword: (password: string) => Promise<void>
}) {
  const { t } = useT()
  const { expire } = useAuth()
  const [password, setPassword] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  async function submit(event: FormEvent) {
    event.preventDefault()
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await nextPaint()
      await onPassword(password)
    } catch (cause) {
      if (cause instanceof UnauthorizedError) expire()
      else setError(serviceErrorText(t, cause, 'lock.failed'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card title={t('lock.passwordTitle')}>
      <p className="intro">
        {making ? t('lock.passwordMake') : t('lock.passwordOpen')}
      </p>
      <form className="stack" onSubmit={(event) => void submit(event)}>
        <div className="field">
          <label htmlFor="lock-password">{t('signin.password')}</label>
          <input
            id="lock-password"
            type="password"
            autoComplete="current-password"
            autoFocus
            value={password}
            onChange={(event) => setPassword(event.target.value)}
          />
        </div>
        {error ? <p className="form-error" role="alert">{error}</p> : null}
        <button
          type="submit"
          className="btn btn-primary"
          disabled={busy || !password}
        >
          {busy ? t('lock.working') : t('signin.continue')}
        </button>
      </form>
    </Card>
  )
}

function ShowCode({
  code,
  onSaved,
}: {
  code: string
  onSaved: () => Promise<void>
}) {
  const { t } = useT()
  const { expire } = useAuth()
  const [busy, setBusy] = useState(false)
  const [copied, setCopied] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // Browsers offer the clipboard only over HTTPS. Without it the person writes
  // the code down or selects it.
  const canCopy = typeof navigator.clipboard?.writeText === 'function'

  async function copy() {
    try {
      await navigator.clipboard.writeText(code)
      setCopied(true)
    } catch {
      // The code stays selectable when the clipboard is refused.
    }
  }

  async function save() {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await nextPaint()
      await onSaved()
    } catch (cause) {
      if (cause instanceof UnauthorizedError) expire()
      else setError(serviceErrorText(t, cause, 'lock.failed'))
      setBusy(false)
    }
  }

  return (
    <Card title={t('lock.codeTitle')}>
      <p>{t('lock.promise')}</p>
      <p>{t('lock.codeIntro')}</p>
      <p className="recovery-code mono" data-testid="chat-recovery-code">
        {code}
      </p>
      <p className="notice notice-warn">{t('lock.codeOnce')}</p>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <div className="btn-row">
        <button
          type="button"
          className="btn btn-primary"
          disabled={busy}
          onClick={() => void save()}
        >
          {busy ? t('lock.working') : t('lock.codeSaved')}
        </button>
        {canCopy ? (
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void copy()}
          >
            {copied ? t('code.copied') : t('code.copy')}
          </button>
        ) : null}
      </div>
    </Card>
  )
}

function AskCode({
  guest,
  onCode,
  onStartOver,
}: {
  guest: boolean
  /** Resolves to false when the code does not open the chats. */
  onCode: (code: string) => Promise<boolean>
  onStartOver: () => Promise<void>
}) {
  const { t } = useT()
  const { expire } = useAuth()
  const [code, setCode] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [confirming, setConfirming] = useState(false)

  async function act(work: () => Promise<void>) {
    if (busy) return
    setBusy(true)
    setError(null)
    try {
      await nextPaint()
      await work()
    } catch (cause) {
      if (cause instanceof UnauthorizedError) expire()
      else setError(serviceErrorText(t, cause, 'lock.failed'))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card title={guest ? t('lock.guestLostTitle') : t('lock.enterTitle')}>
      <p className="intro">
        {guest ? t('lock.guestLost') : t('lock.enterIntro')}
      </p>
      {guest ? null : (
        <form
          className="stack"
          onSubmit={(event) => {
            event.preventDefault()
            void act(async () => {
              if (!(await onCode(code))) setError(t('lock.codeWrong'))
            })
          }}
        >
          <div className="field">
            <label htmlFor="lock-code">{t('lock.code')}</label>
            <input
              id="lock-code"
              type="text"
              className="mono"
              autoComplete="off"
              autoCapitalize="characters"
              spellCheck={false}
              value={code}
              onChange={(event) => setCode(event.target.value)}
            />
          </div>
          <button
            type="submit"
            className="btn btn-primary"
            disabled={busy || !validCode(code)}
          >
            {busy ? t('lock.working') : t('lock.openChats')}
          </button>
        </form>
      )}
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <button
        type="button"
        className={guest ? 'btn btn-secondary' : 'btn-link'}
        onClick={() => setConfirming(true)}
      >
        {guest ? t('lock.startOver') : t('lock.noCode')}
      </button>
      {confirming ? (
        <Modal
          title={t('lock.startOverTitle')}
          onClose={() => setConfirming(false)}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirming(false)}
              >
                {t('report.cancel')}
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => {
                  setConfirming(false)
                  void act(onStartOver)
                }}
              >
                {t('lock.startOverConfirm')}
              </button>
            </>
          }
        >
          <p>{t('lock.startOverBody')}</p>
        </Modal>
      ) : null}
    </Card>
  )
}

/** A guest's only key is in this browser, so signing out ends their chats. */
export function GuestSignOutWarning({
  onCancel,
  onSignOut,
}: {
  onCancel: () => void
  onSignOut: () => void
}) {
  const { t } = useT()
  return (
    <Modal
      title={t('lock.guestSignOutTitle')}
      onClose={onCancel}
      footer={
        <>
          <button type="button" className="btn btn-secondary" onClick={onCancel}>
            {t('lock.staySignedIn')}
          </button>
          <button type="button" className="btn btn-danger" onClick={onSignOut}>
            {t('chat.signOut')}
          </button>
        </>
      }
    >
      <p>{t('lock.guestSignOut')}</p>
    </Modal>
  )
}
