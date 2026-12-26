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
  | { kind: 'guest' }
  | { kind: 'password'; view: ChatKeyView }
  | { kind: 'show-code'; key: ChatKey; code: string; password: string }
  /** Another tab or device made the lock first: the code just shown is void. */
  | { kind: 'void-code' }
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
 * after that, and asks for the backup code after a password reset.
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
        const view = await api.chatKey()
        if (!view.needed && view.locked_chats === 0) {
          // Staff, or an organization that keeps no history: nothing to lock.
          show({ kind: 'ready', key: null, canUnlock: false })
          return
        }
        const local = await checkLocalKey(personId, view)
        if (local.state === 'none' && !view.public_key && !view.has_password) {
          // A guest reads what happens to their chats before the key is made.
          show({ kind: 'guest' })
          return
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

  if (step.kind === 'guest') {
    return (
      <GuestStart
        onUnderstood={async () => {
          // No password and no code: the key stays in this browser.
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
          await start(false)
        }}
      />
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

  if (step.kind === 'void-code') {
    return (
      <Card title={t('lock.voidTitle')}>
        <LockWarning lines={[t('lock.void')]} />
        <button
          type="button"
          className="btn btn-primary"
          onClick={() => void start(true)}
        >
          {t('lock.continue')}
        </button>
      </Card>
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
            if (!(cause instanceof ApiError && cause.code === 'chat_key_exists'))
              throw cause
            // Either the hub stored this key and its answer was lost, or
            // another tab or device made a key first.
            const local = await checkLocalKey(personId, await api.chatKey())
            if (local.state !== 'ok' || local.key.publicKey !== key.publicKey) {
              setStep({ kind: 'void-code' })
              return
            }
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

/** A warning that does not depend on colour: a heavy border and the word. */
export function LockWarning({
  lines,
  alert = true,
}: {
  lines: string[]
  alert?: boolean
}) {
  const { t } = useT()
  return (
    <div
      className="lock-warning"
      role={alert ? 'alert' : undefined}
      data-testid="lock-warning"
    >
      <p className="lock-warning-word">{t('lock.warning')}</p>
      {lines.map((line) => (
        <p key={line}>{line}</p>
      ))}
    </div>
  )
}

/** Run one slow step, with its busy state and a plain error. */
function useStep() {
  const { t } = useT()
  const { expire } = useAuth()
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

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
  return { busy, error, setError, act }
}

function GuestStart({ onUnderstood }: { onUnderstood: () => Promise<void> }) {
  const { t } = useT()
  const { busy, error, act } = useStep()
  return (
    <Card title={t('lock.guestTitle')}>
      <LockWarning
        lines={[t('lock.guestWarn1'), t('lock.guestWarn2'), t('lock.codeWarn3')]}
      />
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <button
        type="button"
        className="btn btn-primary"
        disabled={busy}
        onClick={() => void act(onUnderstood)}
      >
        {busy ? t('lock.working') : t('lock.guestUnderstand')}
      </button>
    </Card>
  )
}

/**
 * The backup code, shown once. Nothing is stored until the person confirms, so
 * leaving the page here means a new key and a new code on the next visit.
 */
function ShowCode({
  code,
  onSaved,
}: {
  code: string
  onSaved: () => Promise<void>
}) {
  const { t } = useT()
  const { busy, error, act } = useStep()
  const [copied, setCopied] = useState(false)
  const [confirmed, setConfirmed] = useState(false)
  const shown = useRef<HTMLParagraphElement>(null)

  async function copy() {
    try {
      await navigator.clipboard.writeText(code)
      setCopied(true)
    } catch {
      // No clipboard on a hub without HTTPS: select the code and copy it the
      // old way. It stays selected if the browser refuses that too.
      if (!shown.current) return
      window.getSelection()?.selectAllChildren(shown.current)
      setCopied(document.execCommand('copy'))
    }
  }

  return (
    <Card title={t('lock.codeTitle')}>
      <LockWarning
        lines={[
          t('lock.codeWarn1'),
          t('lock.codeWarn2'),
          t('lock.codeWarn3'),
          t('lock.codeOnce'),
        ]}
      />
      <p className="recovery-code mono" data-testid="chat-backup-code" ref={shown}>
        {code}
      </p>
      <div className="btn-row lock-code-tools">
        <button
          type="button"
          className="btn btn-secondary"
          onClick={() => void copy()}
        >
          {copied ? t('code.copied') : t('code.copy')}
        </button>
        <button
          type="button"
          className="btn btn-secondary"
          onClick={() => window.print()}
        >
          {t('lock.print')}
        </button>
      </div>
      <label className="lock-confirm">
        <input
          type="checkbox"
          checked={confirmed}
          onChange={(event) => setConfirmed(event.target.checked)}
        />
        <span>{t('lock.codeSaved')}</span>
      </label>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <button
        type="button"
        className="btn btn-primary"
        disabled={busy || !confirmed}
        onClick={() => void act(onSaved)}
      >
        {busy ? t('lock.working') : t('lock.continue')}
      </button>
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
  const { busy, error, setError, act } = useStep()
  const [code, setCode] = useState('')
  // Starting over asks twice: first whether, then the delete itself.
  const [confirming, setConfirming] = useState<'no' | 'ask' | 'delete'>('no')

  return (
    <Card title={guest ? t('lock.guestLostTitle') : t('lock.enterTitle')}>
      <p className="intro">
        {guest ? t('lock.guestLost') : t('lock.enterIntro')}
      </p>
      {guest ? null : <LockWarning alert={false} lines={[t('lock.needCode')]} />}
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
        onClick={() => setConfirming('ask')}
      >
        {guest ? t('lock.startOver') : t('lock.noCode')}
      </button>
      {confirming === 'ask' ? (
        <Modal
          title={t('lock.startOverAsk')}
          onClose={() => setConfirming('no')}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirming('no')}
              >
                {t('report.cancel')}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => setConfirming('delete')}
              >
                {t('lock.startOver')}
              </button>
            </>
          }
        >
          <p>{t('lock.startOverAskBody')}</p>
        </Modal>
      ) : null}
      {confirming === 'delete' ? (
        <Modal
          title={t('lock.startOverTitle')}
          onClose={() => setConfirming('no')}
          footer={
            <>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={() => setConfirming('no')}
              >
                {t('report.cancel')}
              </button>
              <button
                type="button"
                className="btn btn-danger"
                disabled={busy}
                onClick={() => {
                  setConfirming('no')
                  void act(onStartOver)
                }}
              >
                {t('lock.startOverConfirm')}
              </button>
            </>
          }
        >
          <LockWarning lines={[t('lock.startOverBody')]} />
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
      <LockWarning lines={[t('lock.guestSignOut'), t('lock.codeWarn3')]} />
      <p>{t('lock.guestReturn')}</p>
    </Modal>
  )
}
