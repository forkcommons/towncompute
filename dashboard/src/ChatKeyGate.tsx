import { useCallback, useEffect, useRef, useState } from 'react'
import type { ComponentType, FormEvent, ReactNode } from 'react'
import { api, ApiError, UnauthorizedError } from './api'
import { useAuth } from './auth'
import {
  checkLocalKey,
  codeWasShown,
  forgetChatKey,
  lockWithCode,
  lockWithPassword,
  newChatKey,
  newRecoveryCode,
  openWithCode,
  openWithPassword,
  pendingChatKey,
  saveChatKey,
  saveNewChatKey,
  setCodeShown,
  validCode,
  type ChatKey,
} from './chatLock'
import { LanguageSwitch, serviceErrorText, useT } from './i18n'
import type { ChatKeyView, RecoveryLocked } from './types'
import { LockWarning, useLeave } from './lockWarnings'
import { Modal } from './ui'

type Step =
  | { kind: 'loading' }
  | { kind: 'failed' }
  /** The hub's lock is not the one this browser's key opens. Nothing is sent. */
  | { kind: 'mismatch'; view: ChatKeyView }
  | { kind: 'guest' }
  /** `local`: a guest's key that needs its first copies on the hub. */
  | { kind: 'password'; view: ChatKeyView; local?: ChatKey }
  | {
      kind: 'show-code'
      key: ChatKey
      code: string
      recovery: RecoveryLocked
      password: string
      /** The hub has this key already and only its copies are missing. */
      stored: boolean
      /** An earlier code was shown here and never confirmed. */
      earlier: boolean
    }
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

/** Plain words for one failure that is not an error from the hub. */
class StepError extends Error {
  readonly text: Parameters<ReturnType<typeof useT>['t']>[0]
  constructor(text: StepError['text']) {
    super(text)
    this.text = text
  }
}

function stepErrorText(t: ReturnType<typeof useT>['t'], cause: unknown): string {
  return cause instanceof StepError
    ? t(cause.text)
    : serviceErrorText(t, cause, 'lock.failed')
}

async function showCode(
  personId: string,
  key: ChatKey,
  password: string,
  stored: boolean,
): Promise<Step> {
  const code = await newRecoveryCode()
  return {
    kind: 'show-code',
    key,
    code,
    // Made once: a retry sends the same copy, so the hub can tell it apart
    // from another tab's code.
    recovery: await lockWithCode(key, code),
    password,
    stored,
    earlier: codeWasShown(personId),
  }
}

/** The step that follows once the right password is known. */
async function withPassword(
  personId: string,
  view: ChatKeyView,
  password: string,
  local?: ChatKey,
): Promise<Step> {
  if (local) return showCode(personId, local, password, true)
  if (!view.public_key)
    return showCode(personId, await newChatKey(), password, false)
  const key = view.password_locked
    ? await openWithPassword(view.password_locked, password)
    : null
  // The password changed since this copy was locked.
  if (!key) return { kind: 'code', view, password }
  return opened(personId, view, key)
}

function opened(personId: string, view: ChatKeyView, key: ChatKey): Step {
  if (key.publicKey !== view.public_key) return { kind: 'mismatch', view }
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
  const { me, peekPassword, forgetPassword, expire } = useAuth()
  const { t } = useT()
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
          show({ kind: 'mismatch', view })
          return
        }
        // A guest who has set a password since the key was made: the hub has
        // no copy yet, so this browser holds the only key.
        const uncopied =
          local.state === 'ok' && view.has_password && !view.recovery_locked
        if (local.state === 'ok' && !uncopied) {
          show({ kind: 'ready', key: local.key, canUnlock: false })
          return
        }
        if (!view.needed && !unlockStaff && !uncopied) {
          show({ kind: 'ready', key: null, canUnlock: true })
          return
        }
        if (!view.has_password) {
          show({ kind: 'code', view, password: '' })
          return
        }
        const onlyKey = local.state === 'ok' ? local.key : undefined
        const password = peekPassword(personId)
        if (password === null) {
          show({ kind: 'password', view, local: onlyKey })
          return
        }
        show(await withPassword(personId, view, password, onlyKey))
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

  async function startOver(view: ChatKeyView, password: string) {
    const shown = view.public_key ?? ''
    try {
      await api.startOverChatKey({
        public_key: shown,
        ...(view.has_password ? { password } : {}),
      })
    } catch (cause) {
      if (cause instanceof UnauthorizedError) throw cause
      if (cause instanceof ApiError && cause.status < 500) {
        throw cause.code === 'chat_key_changed'
          ? new StepError('lock.startOverChanged')
          : cause
      }
      // The answer was lost. Ask the hub what is true before saying anything.
      const now = await api.chatKey().catch((again: unknown) => {
        throw again instanceof UnauthorizedError
          ? again
          : new StepError('lock.startOverUnknown')
      })
      if (now.public_key === shown) throw new StepError('lock.startOverNot')
    }
    forgetChatKey(personId)
    if (view.needed && view.has_password) {
      // The code of the deleted lock is dead, so the next screen says so.
      setCodeShown(personId, true)
      const empty = { ...view, public_key: null, password_locked: null, recovery_locked: null }
      setStep(await withPassword(personId, empty, password))
    } else {
      await start(false)
    }
  }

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
      <Card key="failed" title={t('lock.failedTitle')}>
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
      <Card key="mismatch" title={t('lock.mismatchTitle')} keyIsUseless>
        <p className="form-error" role="alert">
          {step.view.has_password ? t('lock.mismatch') : t('lock.guestMismatch')}
        </p>
        {step.view.has_password ? null : (
          <StartOver
            label={t('lock.startOver')}
            onStartOver={() => startOver(step.view, '')}
          />
        )}
      </Card>
    )
  }

  if (step.kind === 'guest') {
    return (
      <GuestStart
        onUnderstood={async () => {
          // No password and no code: the key stays in this browser. A key
          // from a try whose answer was lost is used again, never replaced:
          // the hub may have it already.
          const made = await newChatKey()
          const key = pendingChatKey(personId) ?? made
          saveNewChatKey(personId, key, true)
          try {
            await api.createChatKey({ public_key: key.publicKey })
            saveChatKey(personId, key, true)
          } catch (cause) {
            // The hub has a key: this one, or the one of a faster tab. The
            // start below compares it with the keys in this browser.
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
        intro={
          step.local
            ? t('lock.passwordBackup')
            : step.view.public_key
              ? t('lock.passwordOpen')
              : me?.role === 'staff'
                ? t('lock.passwordMakeStaff')
                : t('lock.passwordMake')
        }
        onPassword={async (password) => {
          if (step.local) {
            await api.checkOwnPassword(password)
            setStep(await withPassword(personId, step.view, password, step.local))
            return
          }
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
      <Card key="void" title={t('lock.voidTitle')}>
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
        personId={personId}
        earlier={step.earlier}
        onSaved={async () => {
          const { key, password, stored } = step
          if (!stored) saveNewChatKey(personId, key)
          const copies = {
            public_key: key.publicKey,
            password,
            password_locked: await lockWithPassword(key, password),
            recovery_locked: step.recovery,
          }
          try {
            await (stored ? api.relockChatKey(copies) : api.createChatKey(copies))
          } catch (cause) {
            const code = cause instanceof ApiError ? cause.code : null
            if (code === 'chat_key_changed') {
              // Another tab saved its own code for this key first.
              setStep({ kind: 'void-code' })
              return
            }
            if (code !== 'chat_key_exists') throw cause
            // Either the hub stored this key and its answer was lost, or
            // another tab or device made a key first.
            const local = await checkLocalKey(personId, await api.chatKey())
            if (local.state !== 'ok' || local.key.publicKey !== key.publicKey) {
              setStep({ kind: 'void-code' })
              return
            }
          }
          saveChatKey(personId, key)
          setCodeShown(personId, false)
          setStep({ kind: 'ready', key, canUnlock: false })
        }}
      />
    )
  }

  return (
    <AskCode
      lost={
        step.view.recovery_locked
          ? null
          : step.view.has_password
            ? t('lock.guestLostSignIn')
            : t('lock.guestLost')
      }
      onCode={async (code) => {
        const copy = step.view.recovery_locked
        const key = copy ? await openWithCode(copy, code) : null
        if (!key) return false
        if (key.publicKey !== step.view.public_key) {
          setStep({ kind: 'mismatch', view: step.view })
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
      onStartOver={() => startOver(step.view, step.password)}
    />
  )
}

/** One screen of the lock: whose chats it is about, and a way out. */
function Card({
  title,
  children,
  keyIsUseless = false,
}: {
  title?: string
  children: ReactNode
  /** The key here opens nothing, so signing out loses nothing. */
  keyIsUseless?: boolean
}) {
  const { t } = useT()
  const { me } = useAuth()
  const leaving = useLeave(keyIsUseless)
  const heading = useRef<HTMLHeadingElement>(null)
  // Each step is a new Card, so a screen reader says where the person is now.
  useEffect(() => heading.current?.focus(), [])
  return (
    <main className="auth-screen">
      <div className="auth-card auth-card-lang stack">
        <LanguageSwitch />
        {title ? (
          <h1 ref={heading} tabIndex={-1}>
            {title}
          </h1>
        ) : null}
        {children}
        <div className="lock-account">
          <p className="small muted">
            {me?.email
              ? t('lock.signedInAs', { name: `${me.display_name} (${me.email})` })
              : t('lock.signedInAs', { name: me?.display_name ?? '' })}
          </p>
          <button
            type="button"
            className="btn btn-secondary btn-sm"
            onClick={() => leaving.leave()}
          >
            {t('chat.signOut')}
          </button>
        </div>
        {leaving.view}
      </div>
    </main>
  )
}

/** Let the page paint "working" before the slow password step blocks it. */
function nextPaint(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 30))
}

function AskPassword({
  intro,
  onPassword,
}: {
  intro: string
  onPassword: (password: string) => Promise<void>
}) {
  const { t } = useT()
  const { me, expire } = useAuth()
  const leaving = useLeave()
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
      else setError(stepErrorText(t, cause))
    } finally {
      setBusy(false)
    }
  }

  return (
    <Card title={t('lock.passwordTitle')}>
      <p className="intro">{intro}</p>
      <form className="stack" onSubmit={(event) => void submit(event)}>
        <div className="field">
          <label htmlFor="lock-password">{t('signin.password')}</label>
          <input
            id="lock-password"
            type="password"
            autoComplete="current-password"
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
      {me?.role === 'guest' ? (
        // Reset emails go to members and staff only.
        <p className="small muted">{t('lock.guestForgot')}</p>
      ) : (
        <button
          type="button"
          className="btn-link"
          onClick={() => leaving.leave(true)}
        >
          {t('signin.forgotSummary')}
        </button>
      )}
      {leaving.view}
    </Card>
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
      else setError(stepErrorText(t, cause))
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
  personId,
  earlier,
  onSaved,
}: {
  code: string
  personId: string
  earlier: boolean
  onSaved: () => Promise<void>
}) {
  const { t } = useT()
  const { busy, error, act } = useStep()
  const [copied, setCopied] = useState(false)
  const [confirmed, setConfirmed] = useState(false)
  const shown = useRef<HTMLParagraphElement>(null)
  useEffect(() => setCodeShown(personId, true), [personId])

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
          ...(earlier ? [t('lock.codeEarlier')] : []),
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
  lost,
  onCode,
  onStartOver,
}: {
  /** Why no code can help, when the hub holds no code copy. */
  lost: string | null
  /** Resolves to false when the code does not open the chats. */
  onCode: (code: string) => Promise<boolean>
  onStartOver: () => Promise<void>
}) {
  const { t } = useT()
  const { busy, error, setError, act } = useStep()
  const [code, setCode] = useState('')

  if (lost !== null) {
    return (
      <Card title={t('lock.guestLostTitle')}>
        <p className="intro">{lost}</p>
        <StartOver label={t('lock.startOver')} onStartOver={onStartOver} />
      </Card>
    )
  }
  return (
    <Card title={t('lock.enterTitle')}>
      <p className="intro">{t('lock.enterIntro')}</p>
      <LockWarning alert={false} lines={[t('lock.needCode')]} />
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
        {error ? <p className="form-error" role="alert">{error}</p> : null}
        <button
          type="submit"
          className="btn btn-primary"
          disabled={busy || !validCode(code)}
        >
          {busy ? t('lock.working') : t('lock.openChats')}
        </button>
      </form>
      <StartOver link label={t('lock.noCode')} onStartOver={onStartOver} />
    </Card>
  )
}

/** Delete the old chats for good. It asks twice: first whether, then the
 * delete itself. */
function StartOver({
  label,
  link = false,
  onStartOver,
}: {
  label: string
  link?: boolean
  onStartOver: () => Promise<void>
}) {
  const { t } = useT()
  const { busy, error, act } = useStep()
  const [confirming, setConfirming] = useState<'no' | 'ask' | 'delete'>('no')
  const cancel = (
    <button
      type="button"
      className="btn btn-secondary"
      onClick={() => setConfirming('no')}
    >
      {t('report.cancel')}
    </button>
  )

  return (
    <>
      {error ? <p className="form-error" role="alert">{error}</p> : null}
      <button
        type="button"
        className={link ? 'btn-link' : 'btn btn-secondary'}
        disabled={busy}
        onClick={() => setConfirming('ask')}
      >
        {busy ? t('lock.working') : label}
      </button>
      {confirming === 'ask' ? (
        <Modal
          title={t('lock.startOverAsk')}
          onClose={() => setConfirming('no')}
          footer={
            <>
              {cancel}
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
              {cancel}
              <button
                type="button"
                className="btn btn-danger"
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
    </>
  )
}
