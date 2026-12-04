import { useCallback, useEffect, useRef, useState } from 'react'
import type { FormEvent, KeyboardEvent } from 'react'
import { useNavigate } from 'react-router-dom'
import { api, streamError } from './api'
import { useAuth } from './auth'
import { ChatMarkdown } from './ChatMarkdown'
import { showsBalance } from './format'
import { ReportProblem } from './ReportProblem'
import {
  readChatStream,
  receiptFromHeaders,
  type ChatEvent,
  type ChatReceipt,
} from './chatStream'
import type { ChatSummary, MeSummary, StoredMessage } from './types'

interface UIMessage {
  id: string
  role: 'user' | 'assistant'
  content: string
  receipt?: ChatReceipt | null
}

let localCounter = 0
function localId(prefix: string): string {
  localCounter += 1
  return `${prefix}-${localCounter}`
}

function storedToUi(message: StoredMessage): UIMessage {
  const receipt =
    message.usage_receipt_id || message.served_by
      ? {
          receiptId: message.usage_receipt_id,
          requestId: message.request_id,
          servedBy: message.served_by ?? 'unknown',
          providerKind: message.served_by === 'lucid' ? 'lucid' : 'backup',
          routedVia: message.routed_via,
          receiptVerified: message.receipt_verified,
          phaseReceipt: message.phase_receipt,
          model: message.model ?? 'unknown',
          tokensIn: 0,
          tokensOut: 0,
        }
      : null
  return { id: message.id, role: message.role, content: message.content, receipt }
}

/** The small receipt line under an answer, with details on click. */
function Receipt({ receipt }: { receipt: ChatReceipt }) {
  let line: string
  if (receipt.providerKind === 'lucid') {
    line =
      receipt.routedVia === 'peer' || receipt.routedVia === 'coop'
        ? 'Answered by: a computer in your circle (receipt verified)'
        : "Answered on: this organization's computers"
  } else {
    line = `Answered by: backup provider ${receipt.servedBy}`
  }
  return (
    <details className="receipt">
      <summary>{line}</summary>
      <dl className="receipt-details">
        <div>
          <dt>Receipt</dt>
          <dd className="mono">
            {receipt.receiptId ?? receipt.requestId ?? 'not recorded'}
          </dd>
        </div>
        <div>
          <dt>Model</dt>
          <dd className="mono">{receipt.model}</dd>
        </div>
      </dl>
    </details>
  )
}

export function Chat() {
  const { me, setup, signOut } = useAuth()
  const navigate = useNavigate()
  const [summary, setSummary] = useState<MeSummary | null>(null)
  const [chats, setChats] = useState<ChatSummary[]>([])
  const [activeId, setActiveId] = useState<string | null>(null)
  const [messages, setMessages] = useState<UIMessage[]>([])
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [menuOpen, setMenuOpen] = useState(false)
  const [loadingChat, setLoadingChat] = useState(false)
  const abortRef = useRef<AbortController | null>(null)
  const draftRef = useRef<HTMLTextAreaElement>(null)
  const logRef = useRef<HTMLDivElement>(null)

  const keepHistory = summary?.keep_chat_history ?? true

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
    api
      .chats()
      .then((rows) => {
        if (live) setChats(rows)
      })
      .catch(() => {
        if (live) setError('Your chats could not be loaded.')
      })
    return () => {
      live = false
    }
  }, [summary?.keep_chat_history])

  useEffect(() => {
    logRef.current?.scrollTo?.({ top: logRef.current.scrollHeight })
  }, [messages])

  const openChat = useCallback(
    async (id: string) => {
      if (!keepHistory) return
      setActiveId(id)
      setMenuOpen(false)
      setLoadingChat(true)
      setError(null)
      try {
        const detail = await api.chat(id)
        setMessages(detail.messages.map(storedToUi))
      } catch {
        setMessages([])
        setError('That chat could not be opened.')
      } finally {
        setLoadingChat(false)
      }
    },
    [keepHistory],
  )

  function newChat() {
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
      .catch(() => setError('A new chat could not be started.'))
  }

  function stop() {
    abortRef.current?.abort()
  }

  async function send(content: string, regenerate = false) {
    if (busy) return
    setError(null)
    let chatId = activeId
    if (keepHistory && (!chatId || chatId.startsWith('new-'))) {
      try {
        const created = await api.createChat()
        chatId = created.id
        setChats((current) => [created, ...current])
        setActiveId(created.id)
      } catch {
        setError('A new chat could not be started.')
        return
      }
    }
    if (!chatId) return

    setBusy(true)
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

    try {
      let response: Response
      if (keepHistory) {
        response = await api.sendMessage(
          chatId,
          regenerate ? { content: '', regenerate: true } : { content: question },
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
      if (!response.ok) {
        setMessages((current) =>
          current.filter((message) => message.id !== assistantId),
        )
        setError(await streamError(response))
        return
      }

      const headerReceipt = keepHistory ? null : receiptFromHeaders(response.headers)
      await readChatStream(
        response,
        (event: ChatEvent) => {
          if (event.type === 'delta') {
            streamed = true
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
          } else if (event.type === 'error') {
            setError(event.message)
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
        setError(
          cause instanceof Error && cause.message
            ? cause.message
            : 'The AI is not reachable right now. Please try again in a minute.',
        )
      }
    } finally {
      setBusy(false)
      abortRef.current = null
      if (keepHistory && streamed) {
        api
          .chats()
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
    try {
      await navigator.clipboard.writeText(text)
    } catch {
      // The text stays selectable when the clipboard is refused.
    }
  }

  const lastAssistant = [...messages]
    .reverse()
    .find((message) => message.role === 'assistant')
  // A balance only means something when the organization enforces a cutoff
  // and there is an allowance or top-up behind it. Otherwise show nothing.
  const balance = showsBalance(summary)
    ? `${(summary!.balance_cents / 100).toFixed(2)} credits left this month`
    : null

  return (
    <div className="chat-app">
      <aside
        id="chat-sidebar"
        className={`chat-sidebar${menuOpen ? ' is-open' : ''}`}
        aria-label="Your chats"
      >
        <div className="chat-sidebar-head">
          <span className="chat-brand">{setup?.org_name ?? 'TownCompute'}</span>
          <button
            type="button"
            className="btn btn-secondary btn-sm chat-menu-close"
            onClick={() => setMenuOpen(false)}
          >
            Close
          </button>
        </div>
        <button type="button" className="btn btn-primary" onClick={newChat}>
          New chat
        </button>
        <nav className="chat-list" aria-label="Chats">
          {chats.length === 0 ? (
            <p className="muted small">Your chats will appear here.</p>
          ) : (
            chats.map((chat) => (
              <button
                key={chat.id}
                type="button"
                className={`chat-list-item${chat.id === activeId ? ' active' : ''}`}
                aria-current={chat.id === activeId ? 'page' : undefined}
                onClick={() => void openChat(chat.id)}
              >
                {chat.title}
              </button>
            ))
          )}
        </nav>
        <a
          className="chat-source"
          href="https://github.com/forkcommons/towncompute"
          rel="noreferrer noopener"
        >
          Source code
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
            Chats
          </button>
          <span className="chat-org">{setup?.org_name ?? 'TownCompute'}</span>
          {balance ? <span className="chat-balance">{balance}</span> : null}
          <span className="chat-who">
            {me?.display_name}
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => {
                void signOut().then(() => navigate('/signin', { replace: true }))
              }}
            >
              Sign out
            </button>
          </span>
        </header>

        <div
          className="chat-log"
          role="log"
          aria-live="polite"
          aria-label="Conversation"
          ref={logRef}
        >
          {loadingChat ? <p className="loading">Opening chat…</p> : null}
          {!loadingChat && messages.length === 0 ? (
            <div className="chat-empty">
              <h1>Ask anything</h1>
              <p className="muted">
                Your answers come from this organization&apos;s own computers.
              </p>
            </div>
          ) : null}
          {messages.map((message) => (
            <article
              key={message.id}
              className={`message message-${message.role}`}
              aria-label={message.role === 'user' ? 'Your message' : 'Answer'}
            >
              <div className="message-body">
                {message.role === 'assistant' ? (
                  message.content ? (
                    <ChatMarkdown content={message.content} />
                  ) : (
                    <p className="muted">Thinking…</p>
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
                    Copy reply
                  </button>
                  {lastAssistant?.id === message.id ? (
                    <button
                      type="button"
                      className="btn-link"
                      onClick={() => void send('', true)}
                      disabled={busy}
                    >
                      Regenerate
                    </button>
                  ) : null}
                </div>
              ) : null}
              {message.role === 'assistant' && message.receipt ? (
                <Receipt receipt={message.receipt} />
              ) : null}
            </article>
          ))}
        </div>

        <form className="composer" onSubmit={submit}>
          <label className="sr-only" htmlFor="chat-input">
            Message
          </label>
          <textarea
            id="chat-input"
            ref={draftRef}
            rows={2}
            placeholder="Type a message. Enter sends, Shift+Enter adds a line."
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={onKeyDown}
            aria-describedby="chat-input-help"
          />
          <span id="chat-input-help" className="sr-only">
            Press Enter to send, or Shift and Enter for a new line.
          </span>
          <div className="composer-actions">
            {busy ? (
              <button type="button" className="btn btn-secondary" onClick={stop}>
                Stop
              </button>
            ) : (
              <button
                type="submit"
                className="btn btn-primary"
                disabled={!draft.trim()}
              >
                Send
              </button>
            )}
          </div>
        </form>
        {error ? (
          <p className="form-error chat-error" role="alert">
            {error}
          </p>
        ) : null}
        <footer className="chat-footer">
          <a
            href="https://github.com/forkcommons/towncompute"
            rel="noreferrer noopener"
          >
            Source code
          </a>{' '}
          · TownCompute is free software under AGPL-3.0-or-later ·{' '}
          <ReportProblem />
        </footer>
      </div>
    </div>
  )
}
