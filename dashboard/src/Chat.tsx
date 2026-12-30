import { useCallback, useEffect, useRef, useState } from 'react'
import type { FormEvent, KeyboardEvent } from 'react'
import { answeredByText } from './answeredBy'
import { api, ApiError, streamError, UnauthorizedError } from './api'
import { useAuth } from './auth'
import type { ChatKeyState } from './ChatKeyGate'
import { historyFor, openMessages, openTitles } from './chatLock'
import { copyText } from './clipboard'
import { ChatMarkdown } from './ChatMarkdown'
import { useLeave } from './lockWarnings'
import { money, showsBalance } from './format'
import { ReportProblem } from './ReportProblem'
import {
  LanguageSwitch,
  serviceError,
  serviceErrorText,
  useT,
  type Lang,
} from './i18n'
import { TOWNCOMPUTE_SOURCE } from './sourceLinks'
import {
  readChatStream,
  receiptFromHeaders,
  type ChatEvent,
  type ChatReceipt,
  type WebSearchStatus,
  type WebSource,
} from './chatStream'
import type { ChatSummary, MeSummary, StoredMessage } from './types'

interface UIMessage {
  id: string
  role: 'user' | 'assistant'
  content: string
  receipt?: ChatReceipt | null
  /** Web sources shown under this answer. */
  sources?: WebSource[]
  /** What this turn's web search did, when search was on. */
  searchStatus?: WebSearchStatus
  /** The phrases the automatic search used. */
  searchQueries?: string[]
}

let localCounter = 0
function localId(prefix: string): string {
  localCounter += 1
  return `${prefix}-${localCounter}`
}

/** "Dec 4" in the reader's language, from an ISO date. */
function shortDate(iso: string | null, lang: Lang): string {
  if (!iso) return ''
  const date = new Date(iso)
  if (Number.isNaN(date.getTime())) return ''
  return new Intl.DateTimeFormat(lang === 'es' ? 'es' : 'en', {
    month: 'short',
    day: 'numeric',
  }).format(date)
}

/** Turn a refused chat request into plain words in the page language. */
function chatErrorText(
  t: ReturnType<typeof useT>['t'],
  lang: Lang,
  refused: { message: string; code: string | null; resetsAt: string | null },
  orgName: string,
): string {
  const org = orgName.trim() || t('org.this')
  if (refused.code === 'allowance_exceeded') {
    const date = shortDate(refused.resetsAt, lang)
    return date
      ? t('error.allowance_exceeded_reset', { date, org })
      : t('error.allowance_exceeded', { org })
  }
  return serviceError(t, refused.code, refused.message)
}

/** True when the page is on plain HTTP and not on this computer. */
function insecureConnection(): boolean {
  if (typeof window === 'undefined') return false
  const { protocol, hostname } = window.location
  if (protocol !== 'http:') return false
  const host = hostname.toLowerCase()
  return (
    host !== 'localhost' &&
    host !== '127.0.0.1' &&
    host !== '[::1]' &&
    host !== '::1'
  )
}

/** True on a touch screen or a narrow window, where the Enter hint is wrong. */
function useTouchKeyboard(): boolean {
  const [touch, setTouch] = useState<boolean>(
    () =>
      typeof window !== 'undefined' &&
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(pointer: coarse), (max-width: 820px)').matches,
  )
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return
    const query = window.matchMedia('(pointer: coarse), (max-width: 820px)')
    const update = () => setTouch(query.matches)
    query.addEventListener('change', update)
    return () => query.removeEventListener('change', update)
  }, [])
  return touch
}

function storedToUi(message: StoredMessage): UIMessage {
  const receipt =
    message.usage_receipt_id || message.served_by
      ? {
          receiptId: message.usage_receipt_id,
          requestId: message.request_id,
          servedBy: message.served_by ?? 'unknown',
          providerKind:
            message.served_by === 'lucid'
              ? 'lucid'
              : message.served_by === 'strata'
                ? 'strata'
                : 'backup',
          routedVia: message.routed_via,
          receiptVerified: message.receipt_verified,
          phaseReceipt: message.phase_receipt,
          model: message.model ?? 'unknown',
          tokensIn: 0,
          tokensOut: 0,
        }
      : null
  return {
    id: message.id,
    role: message.role,
    content: message.content,
    receipt,
    sources: Array.isArray(message.sources) ? message.sources : undefined,
  }
}

/** The small receipt line under an answer, with details on click. */
function Receipt({ receipt }: { receipt: ChatReceipt }) {
  const { t } = useT()
  return (
    <details className="receipt">
      <summary>{answeredByText(t, receipt)}</summary>
      <dl className="receipt-details">
        <div>
          <dt>{t('chat.receipt')}</dt>
          <dd className="mono">
            {receipt.receiptId ?? receipt.requestId ?? t('chat.notRecorded')}
          </dd>
        </div>
        <div>
          <dt>{t('chat.model')}</dt>
          <dd className="mono">{receipt.model}</dd>
        </div>
      </dl>
    </details>
  )
}

export function Chat({ lock }: { lock: ChatKeyState }) {
  const { me, setup, expire, refresh, personChanged } = useAuth()
  const leaving = useLeave()
  const { lang, t } = useT()
  const touch = useTouchKeyboard()
  const [summary, setSummary] = useState<MeSummary | null>(null)
  const showHttpsWarning = insecureConnection()
  const [chats, setChats] = useState<ChatSummary[]>([])
  const [chatListState, setChatListState] = useState<
    'idle' | 'loading' | 'ready' | 'failed'
  >('idle')
  const [activeId, setActiveId] = useState<string | null>(null)
  const [messages, setMessages] = useState<UIMessage[]>([])
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  // Shown while the service waits for a free AI slot (it retries a busy
  // engine for up to 30 seconds before answering "busy").
  const [waiting, setWaiting] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [menuOpen, setMenuOpen] = useState(false)
  const [loadingChat, setLoadingChat] = useState(false)
  // The active chat did not open. Its place must not look like a new chat.
  const [openFailed, setOpenFailed] = useState(false)
  const abortRef = useRef<AbortController | null>(null)
  const draftRef = useRef<HTMLTextAreaElement>(null)
  const logRef = useRef<HTMLDivElement>(null)

  const keepHistory = summary?.keep_chat_history ?? true
  const isStaff = me?.role === 'staff'
  const chatKey = lock.key
  // A staff member can read a chat locked before they joined the staff, but
  // not add to it: staff chats stay readable to the organization.
  const readOnly =
    isStaff &&
    chats.some(
      (chat) => chat.id === activeId && (chat.sealed || chat.before_staff),
    )

  useEffect(() => {
    let live = true
    api
      .meSummary()
      .then((value) => {
        if (live) setSummary(value)
      })
      .catch(() => {
        // Balance stays hidden when it is unknown.
      })
    return () => {
      live = false
    }
  }, [])

  useEffect(() => {
    if (!summary?.keep_chat_history) return
    let live = true
    // The fetch begins an external request; mark the list as loading for it.
    // oxlint-disable-next-line react/set-state-in-effect
    setChatListState('loading')
    api
      .chats()
      .then((rows) => openTitles(rows, chatKey))
      .then((rows) => {
        if (!live) return
        setChats(rows)
        setChatListState('ready')
      })
      .catch((cause: unknown) => {
        if (!live) return
        if (cause instanceof UnauthorizedError) {
          expire()
          return
        }
        setChatListState('failed')
        setError(t('chat.loadError'))
      })
    return () => {
      live = false
    }
  }, [summary?.keep_chat_history, t, chatKey, expire])

  useEffect(() => {
    logRef.current?.scrollTo?.({ top: logRef.current.scrollHeight })
  }, [messages])

  const openChat = useCallback(
    async (id: string) => {
      if (!keepHistory) return
      setActiveId(id)
      setMenuOpen(false)
      setLoadingChat(true)
      setOpenFailed(false)
      setError(null)
      try {
        const detail = await api.chat(id)
        setMessages((await openMessages(detail, chatKey)).map(storedToUi))
      } catch (cause) {
        setMessages([])
        if (cause instanceof UnauthorizedError) expire()
        else setOpenFailed(true)
      } finally {
        setLoadingChat(false)
      }
    },
    [keepHistory, chatKey, expire],
  )

  /** Someone else may have signed in on this browser in another tab. Ask the
   * hub who it is; another person gets their own page. */
  function checkPerson(status: number, code: string | null) {
    if (status === 404 || code === 'signed_in_changed' || code === 'chat_key_changed')
      void refresh()
  }

  function newChat() {
    setOpenFailed(false)
    setMessages([])
    setDraft('')
    setError(null)
    setMenuOpen(false)
    if (!keepHistory) {
      setActiveId(localId('local'))
      draftRef.current?.focus()
      return
    }
    api
      .createChat()
      .then((chat) => {
        setChats((current) => [chat, ...current])
        setActiveId(chat.id)
        draftRef.current?.focus()
      })
      .catch((cause: unknown) => {
        if (cause instanceof UnauthorizedError) expire()
        else setError(serviceErrorText(t, cause, 'chat.newChatError'))
      })
  }

  function stop() {
    abortRef.current?.abort()
  }

  const [finishedId, setFinishedId] = useState('')
  const [announcement, setAnnouncement] = useState('')
  useEffect(() => {
    if (!finishedId) return
    // The words as shown, without the markdown marks or the copy buttons.
    const body = logRef.current
      ?.querySelector(`[data-message="${finishedId}"] .message-body`)
      ?.cloneNode(true) as HTMLElement | undefined
    body?.querySelectorAll('button').forEach((button) => button.remove())
    // Reading the rendered answer back is reading an external system.
    // oxlint-disable-next-line react/set-state-in-effect
    setAnnouncement(body?.textContent?.trim() ?? '')
  }, [finishedId])

  async function send(content: string, regenerate = false) {
    if (busy || readOnly || openFailed) return
    setError(null)
    let chatId = activeId
    if (keepHistory && (!chatId || chatId.startsWith('new-'))) {
      try {
        const created = await api.createChat()
        chatId = created.id
        setChats((current) => [created, ...current])
        setActiveId(created.id)
      } catch (cause) {
        if (cause instanceof UnauthorizedError) expire()
        else setError(serviceErrorText(t, cause, 'chat.newChatError'))
        return
      }
    }
    if (!chatId) return

    setBusy(true)
    setAnnouncement('')
    const question = content.trim()
    const history = messages
    const assistantId = localId('answer')
    if (regenerate) {
      setMessages((current) => {
        const next = [...current]
        while (next.length && next[next.length - 1].role === 'assistant') next.pop()
        return [...next, { id: assistantId, role: 'assistant', content: '' }]
      })
    } else {
      setMessages((current) => [
        ...current,
        { id: localId('you'), role: 'user', content: question },
        { id: assistantId, role: 'assistant', content: '' },
      ])
      setDraft('')
    }

    const controller = new AbortController()
    abortRef.current = controller
    let streamed = false
    setWaiting(false)
    const waitTimer = setTimeout(() => setWaiting(true), 1200)

    try {
      let response: Response
      if (keepHistory) {
        // The hub cannot read a locked chat, so the page opens what is saved
        // now and sends it along. Reading it fresh keeps it right after a
        // failed or stopped answer and when a second tab is open.
        const locked = chatKey && !isStaff
          ? {
              public_key: chatKey.publicKey,
              history: historyFor(
                await openMessages(await api.chat(chatId), chatKey),
                regenerate,
              ),
            }
          : {}
        response = await api.sendMessage(
          chatId,
          regenerate
            ? { content: '', regenerate: true, lang, ...locked }
            : { content: question, lang, ...locked },
          controller.signal,
        )
      } else {
        const conversation = [
          ...history.map((message) => ({
            role: message.role,
            content: message.content,
          })),
          ...(regenerate ? [] : [{ role: 'user' as const, content: question }]),
        ]
        response = await api.directChat(
          { messages: conversation, stream: true },
          controller.signal,
        )
      }
      if (response.status === 401) {
        expire()
        return
      }
      if (!response.ok) {
        setMessages((current) =>
          current.filter((message) => message.id !== assistantId),
        )
        {
          const refused = await streamError(response)
          setError(chatErrorText(t, lang, refused, setup?.org_name ?? ''))
          checkPerson(response.status, refused.code)
        }
        return
      }

      const headerReceipt = keepHistory ? null : receiptFromHeaders(response.headers)
      await readChatStream(
        response,
        (event: ChatEvent) => {
          if (event.type === 'delta') {
            streamed = true
            clearTimeout(waitTimer)
            setWaiting(false)
            setMessages((current) =>
              current.map((message) =>
                message.id === assistantId
                  ? { ...message, content: message.content + event.text }
                  : message,
              ),
            )
          } else if (event.type === 'done') {
            setMessages((current) =>
              current.map((message) =>
                message.id === assistantId
                  ? { ...message, receipt: event.receipt }
                  : message,
              ),
            )
          } else if (event.type === 'websearch') {
            setMessages((current) =>
              current.map((message) =>
                message.id === assistantId
                  ? {
                      ...message,
                      sources: event.search.sources,
                      searchStatus: event.search.status,
                      searchQueries: event.search.queries,
                    }
                  : message,
              ),
            )
          } else if (event.type === 'error') {
            setError(t('chat.stoppedEarly'))
          }
        },
        controller.signal,
      )
      if (headerReceipt) {
        setMessages((current) =>
          current.map((message) =>
            message.id === assistantId
              ? { ...message, receipt: headerReceipt }
              : message,
          ),
        )
      }
    } catch (cause) {
      if (!controller.signal.aborted) {
        setMessages((current) =>
          current.filter(
            (message) => message.id !== assistantId || message.content !== '',
          ),
        )
        if (cause instanceof UnauthorizedError) expire()
        else setError(serviceErrorText(t, cause, 'chat.genericError'))
        if (cause instanceof ApiError) checkPerson(cause.status, cause.code)
      }
    } finally {
      // Stop, an error or an empty answer leaves no "Thinking…" behind.
      setMessages((current) =>
        current.filter(
          (message) => message.id !== assistantId || message.content !== '',
        ),
      )
      setFinishedId(assistantId)
      clearTimeout(waitTimer)
      setWaiting(false)
      setBusy(false)
      abortRef.current = null
      if (keepHistory && streamed) {
        api
          .chats()
          .then((rows) => openTitles(rows, chatKey))
          .then(setChats)
          .catch(() => undefined)
      }
    }
  }

  function submit(event: FormEvent) {
    event.preventDefault()
    if (!draft.trim() || busy) return
    void send(draft)
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      if (!busy && draft.trim()) void send(draft)
    }
  }

  async function copy(text: string) {
    // When nothing can be copied the answer stays selectable on the page.
    await copyText(text)
  }

  const lastAssistant = [...messages]
    .reverse()
    .find((message) => message.role === 'assistant')
  // A balance only means something when the organization enforces a cutoff
  // and there is an allowance or top-up behind it. Otherwise show nothing.
  // Residents see credits only; staff see dollars with the credits beside them.
  const balance = showsBalance(summary)
    ? me?.role === 'staff'
      ? t('chat.balanceStaff', {
          dollars: money(summary!.balance_cents),
          credits: summary!.balance_cents,
        })
      : t('chat.balance', { amount: summary!.balance_cents })
    : null

  return (
    <div className="chat-app">
      <aside
        id="chat-sidebar"
        className={`chat-sidebar${menuOpen ? ' is-open' : ''}`}
        aria-label={t('chat.yourChats')}
      >
        <div className="chat-sidebar-head">
          <span className="chat-brand">{setup?.org_name ?? 'TownCompute'}</span>
          <button
            type="button"
            className="btn btn-secondary btn-sm chat-menu-close"
            onClick={() => setMenuOpen(false)}
          >
            {t('chat.close')}
          </button>
        </div>
        <button type="button" className="btn btn-primary" onClick={newChat}>
          {t('chat.newChat')}
        </button>
        <nav className="chat-list" aria-label={t('chat.chatList')}>
          {chatListState === 'loading' ? (
            <p className="chat-list-hint small">{t('chat.loadingChats')}</p>
          ) : chatListState === 'failed' ? null : chats.length === 0 ? (
            <p className="chat-list-hint small">{t('chat.chatsHint')}</p>
          ) : (
            chats.map((chat) => (
              <button
                key={chat.id}
                type="button"
                className={`chat-list-item${chat.id === activeId ? ' active' : ''}`}
                aria-current={chat.id === activeId ? 'page' : undefined}
                onClick={() => void openChat(chat.id)}
              >
                {chat.unreadable
                  ? t('chat.unreadable')
                  : chat.sealed && !chatKey
                  ? t('chat.lockedTitle')
                  : chat.title === 'New chat'
                    ? t('chat.newChat')
                    : chat.title}
              </button>
            ))
          )}
        </nav>
        <a
          className="chat-source"
          href={TOWNCOMPUTE_SOURCE}
          rel="noreferrer noopener"
        >
          {t('chat.source')}
        </a>
        <a
          className="chat-source"
          href={import.meta.env.VITE_LUCID_SOURCE_URL}
          rel="noreferrer noopener"
        >
          {t('chat.lucidSource')}
        </a>
      </aside>

      <div className="chat-main">
        <header className="chat-topbar">
          <button
            type="button"
            className="btn btn-secondary btn-sm chat-menu-button"
            aria-expanded={menuOpen}
            aria-controls="chat-sidebar"
            onClick={() => setMenuOpen((open) => !open)}
          >
            {t('chat.chats')}
          </button>
          <span className="chat-org">{setup?.org_name ?? 'TownCompute'}</span>
          {balance ? (
            <span className="chat-balance">
              {balance}
              <span className="chat-balance-help">{t('chat.balanceHelp')}</span>
            </span>
          ) : null}
          <span className="chat-who">
            {me?.display_name}
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => leaving.leave()}
            >
              {t('chat.signOut')}
            </button>
          </span>
        </header>

        <main className="chat-content">
        {/* The empty and the failed chat have their own visible heading. */}
        {messages.length > 0 ? (
          <h1 className="sr-only">{t('chat.conversation')}</h1>
        ) : null}
        {personChanged ? (
          <p className="notice notice-warn" role="alert">
            {t('error.signed_in_changed')}
          </p>
        ) : null}

        {showHttpsWarning ? (
          <p
            className="notice notice-warn chat-insecure-warning"
            role="status"
          >
            {t('chat.insecureConnection')}
          </p>
        ) : null}

        {isStaff && keepHistory ? (
          <p className="notice chat-staff-note" data-testid="staff-chat-note">
            {t('chat.staffNote')}
            {chats.some((chat) => chat.sealed) ? ` ${t('chat.staffOld')}` : null}
            {lock.canUnlock ? (
              <>
                {' '}
                <button type="button" className="btn-link" onClick={lock.unlock}>
                  {t('chat.staffUnlock')}
                </button>
              </>
            ) : null}
          </p>
        ) : null}

        <div
          className="chat-log"
          role="log"
          aria-live="off"
          aria-busy={busy}
          aria-label={t('chat.conversation')}
          ref={logRef}
        >
          {loadingChat ? <p className="loading">{t('chat.opening')}</p> : null}
          {openFailed ? (
            <div className="chat-empty" role="alert">
              <h1>{t('chat.openError')}</h1>
              <p className="muted">
                {lock.canUnlock ? t('chat.openErrorLocked') : t('chat.openErrorBody')}
              </p>
              {activeId && !lock.canUnlock ? (
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => void openChat(activeId)}
                >
                  {t('common.tryAgain')}
                </button>
              ) : null}
            </div>
          ) : null}
          {!loadingChat && !openFailed && messages.length === 0 ? (
            <div className="chat-empty">
              <h1>{t('chat.emptyTitle')}</h1>
              <p className="muted">{t('chat.emptyBody')}</p>
              {chatKey && !isStaff ? (
                <p className="muted small" data-testid="chat-lock-note">
                  {t('lock.promise')}
                </p>
              ) : null}
            </div>
          ) : null}
          {messages.map((message) => (
            <article
              key={message.id}
              data-message={message.id}
              className={`message message-${message.role}`}
              aria-label={message.role === 'user' ? t('chat.yourMessage') : t('chat.answer')}
            >
              <div className="message-body">
                {message.role === 'assistant' ? (
                  message.content ? (
                    <ChatMarkdown content={message.content} />
                  ) : (
                    <p className="muted">{t('chat.thinking')}</p>
                  )
                ) : (
                  <p className="plain-text">{message.content}</p>
                )}
              </div>
              {message.role === 'assistant' && message.content ? (
                <div className="message-actions">
                  <button
                    type="button"
                    className="btn-link"
                    onClick={() => void copy(message.content)}
                  >
                    {t('chat.copyReply')}
                  </button>
                  {lastAssistant?.id === message.id ? (
                    <button
                      type="button"
                      className="btn-link"
                      onClick={() => void send('', true)}
                      disabled={busy || readOnly}
                    >
                      {t('chat.regenerate')}
                    </button>
                  ) : null}
                </div>
              ) : null}
              {message.role === 'assistant' &&
              message.searchStatus === 'ok' &&
              message.searchQueries &&
              message.searchQueries.length > 0 ? (
                <p className="muted small message-search-note">
                  {t('chat.searchedFor', {
                    phrases: message.searchQueries.join(' · '),
                  })}
                </p>
              ) : null}
              {message.role === 'assistant' &&
              message.sources &&
              message.sources.length > 0 ? (
                <div className="message-sources">
                  <p className="message-sources-title">{t('chat.sources')}</p>
                  <ol className="message-sources-list">
                    {message.sources.map((source) => (
                      <li key={source.n}>
                        <a
                          href={source.url}
                          target="_blank"
                          rel="noopener noreferrer"
                        >
                          [{source.n}] {source.title}
                        </a>
                      </li>
                    ))}
                  </ol>
                </div>
              ) : null}
              {message.role === 'assistant' &&
              (message.searchStatus === 'empty' ||
                message.searchStatus === 'failed' ||
                message.searchStatus === 'limited') ? (
                <p className="muted small message-search-note">
                  {t('chat.noWebResults')}
                </p>
              ) : null}
              {message.role === 'assistant' && message.receipt ? (
                <Receipt receipt={message.receipt} />
              ) : null}
            </article>
          ))}
        </div>

        {/* Screen readers hear the answer once, when it is complete. */}
        <p className="sr-only" role="status" data-testid="chat-announce">
          {announcement}
        </p>

        {busy && waiting ? (
          <p className="muted small" role="status" data-testid="chat-waiting">
            {t('chat.waitingForSlot')}
          </p>
        ) : null}

        <form className="composer" onSubmit={submit}>
          <label className="sr-only" htmlFor="chat-input">
            {t('chat.inputLabel')}
          </label>
          <textarea
            id="chat-input"
            ref={draftRef}
            rows={2}
            placeholder={
              touch ? t('chat.inputPlaceholderTouch') : t('chat.inputPlaceholder')
            }
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={onKeyDown}
            disabled={readOnly || openFailed}
            aria-describedby="chat-input-help"
          />
          <span id="chat-input-help" className="sr-only">
            {t('chat.inputHelp')}
          </span>
          <div className="composer-actions">
            {busy ? (
              <button type="button" className="btn btn-secondary" onClick={stop}>
                {t('chat.stop')}
              </button>
            ) : (
              <button
                type="submit"
                className="btn btn-primary"
                disabled={!draft.trim() || readOnly || openFailed}
              >
                {t('chat.send')}
              </button>
            )}
          </div>
        </form>
        {readOnly ? (
          <p className="muted small chat-error">{t('error.chat_read_only')}</p>
        ) : null}
        {leaving.view}
        {error ? (
          <p className="form-error chat-error" role="alert">
            {error}
          </p>
        ) : null}
        </main>
        <footer className="chat-footer">
          <a href={TOWNCOMPUTE_SOURCE} rel="noreferrer noopener">
            {t('chat.source')}
          </a>{' '}
          · {t('chat.license')}
          {' · '}
          <a href={import.meta.env.VITE_LUCID_SOURCE_URL} rel="noreferrer noopener">
            {t('chat.lucidSource')}
          </a>
          {me?.role !== 'staff' ? (
            <>
              {' · '}
              <a href="/welcome">{t('chat.privacy')}</a>
            </>
          ) : null}
          {' · '}
          <LanguageSwitch />
          {' · '}
          <ReportProblem />
        </footer>
      </div>
    </div>
  )
}
