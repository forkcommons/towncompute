/** Parsing for the chat page's answer stream.
 *
 * The service (and the plain `/v1/chat/completions` route used when an
 * organization keeps no chat history) sends OpenAI-shaped SSE: one `data:`
 * JSON chunk per event, ending with `[DONE]`. The chat routes add one final
 * `{ "done": true, ... }` event carrying the receipt.
 */

export interface ChatReceipt {
  receiptId: string | null
  requestId: string | null
  servedBy: string
  providerKind: string
  routedVia: string | null
  receiptVerified: string | null
  phaseReceipt: string | null
  model: string
  tokensIn: number
  tokensOut: number
}

/** One web result shown under an answer. */
export interface WebSource {
  n: number
  title: string
  url: string
  snippet?: string
}

export type WebSearchStatus =
  | 'ok'
  | 'empty'
  | 'failed'
  | 'limited'
  | 'off'
  | 'skipped'

/** How a turn's search was planned: by the model or by the keyword rule. */
export type WebSearchPlanner = 'model' | 'keywords'

/** What a searching turn's web search did, sent before the answer. */
export interface WebSearchInfo {
  status: WebSearchStatus
  sources: WebSource[]
  /** The phrases that were searched. Empty when nothing was searched. */
  queries: string[]
  /** Which path chose the phrases, or null when nothing was searched. */
  planner: WebSearchPlanner | null
}

export type ChatEvent =
  | { type: 'delta'; text: string }
  | { type: 'done'; receipt: ChatReceipt }
  | { type: 'websearch'; search: WebSearchInfo }
  | { type: 'error'; message: string }

const WEB_SEARCH_STATUSES: WebSearchStatus[] = [
  'ok',
  'empty',
  'failed',
  'limited',
  'off',
  'skipped',
]

function asQueries(value: unknown): string[] {
  if (!Array.isArray(value)) return []
  return value.filter(
    (item): item is string => typeof item === 'string' && item !== '',
  )
}

function asWebSources(value: unknown): WebSource[] {
  if (!Array.isArray(value)) return []
  const sources: WebSource[] = []
  for (const item of value) {
    if (!item || typeof item !== 'object') continue
    const entry = item as Record<string, unknown>
    const title = asString(entry.title)
    const url = asString(entry.url)
    const n = typeof entry.n === 'number' ? entry.n : sources.length + 1
    if (!title || !url) continue
    const snippet = asString(entry.snippet)
    sources.push(snippet ? { n, title, url, snippet } : { n, title, url })
  }
  return sources
}

function asString(value: unknown): string | null {
  return typeof value === 'string' && value !== '' ? value : null
}

function asNumber(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0
}

/** Turn one `data:` payload into an event, or null when it carries nothing. */
export function parseChatEvent(payload: string): ChatEvent | null {
  let value: unknown
  try {
    value = JSON.parse(payload)
  } catch {
    return null
  }
  if (!value || typeof value !== 'object') return null
  const chunk = value as Record<string, unknown>

  if (typeof chunk.error === 'string') {
    return { type: 'error', message: chunk.error }
  }

  if (chunk.towncompute_web_search && typeof chunk.towncompute_web_search === 'object') {
    const raw = chunk.towncompute_web_search as Record<string, unknown>
    const status = WEB_SEARCH_STATUSES.find((candidate) => candidate === raw.status)
    if (status) {
      const planner =
        raw.planner === 'model' || raw.planner === 'keywords'
          ? raw.planner
          : null
      return {
        type: 'websearch',
        search: {
          status,
          sources: asWebSources(raw.sources),
          queries: asQueries(raw.queries),
          planner,
        },
      }
    }
  }

  if (chunk.done === true) {
    return {
      type: 'done',
      receipt: {
        receiptId: asString(chunk.receipt_id),
        requestId: asString(chunk.request_id),
        servedBy: asString(chunk.served_by) ?? 'unknown',
        providerKind: asString(chunk.provider_kind) ?? 'unknown',
        routedVia: asString(chunk.routed_via),
        receiptVerified: asString(chunk.receipt_verified),
        phaseReceipt: asString(chunk.phase_receipt),
        model: asString(chunk.model) ?? 'unknown',
        tokensIn: asNumber(chunk.tokens_in),
        tokensOut: asNumber(chunk.tokens_out),
      },
    }
  }

  const choices = Array.isArray(chunk.choices) ? chunk.choices : []
  const first = choices[0] as Record<string, unknown> | undefined
  const delta = first?.delta as Record<string, unknown> | undefined
  const text = asString(delta?.content)
  if (text !== null) return { type: 'delta', text }
  return null
}

/** Incremental SSE decoder: feed it text chunks as they arrive. */
export class ChatStreamDecoder {
  private buffer = ''

  push(chunk: string): ChatEvent[] {
    this.buffer += chunk
    const events: ChatEvent[] = []
    let separator = this.buffer.indexOf('\n\n')
    while (separator !== -1) {
      const block = this.buffer.slice(0, separator)
      this.buffer = this.buffer.slice(separator + 2)
      const event = parseBlock(block)
      if (event) events.push(event)
      separator = this.buffer.indexOf('\n\n')
    }
    return events
  }

  /** Anything left when the stream closes without a final blank line. */
  flush(): ChatEvent[] {
    const rest = this.buffer.trim()
    this.buffer = ''
    if (!rest) return []
    const event = parseBlock(rest)
    return event ? [event] : []
  }
}

function parseBlock(block: string): ChatEvent | null {
  for (const raw of block.split('\n')) {
    const line = raw.replace(/\r$/, '')
    if (!line.startsWith('data:')) continue
    const payload = line.slice(5).trim()
    if (!payload || payload === '[DONE]') continue
    const event = parseChatEvent(payload)
    if (event) return event
  }
  return null
}

/** Receipt facts carried as response headers (the plain chat route). */
export function receiptFromHeaders(headers: Headers): ChatReceipt {
  return {
    receiptId: null,
    requestId: null,
    servedBy: headers.get('x-towncompute-served-by') ?? 'unknown',
    providerKind: (() => {
      const served = headers.get('x-towncompute-served-by') ?? ''
      if (served === 'lucid') return 'lucid'
      if (served === 'strata') return 'strata'
      return 'backup'
    })(),
    routedVia: headers.get('x-lucid-routed-via'),
    receiptVerified: headers.get('x-lucid-receipt-verified'),
    phaseReceipt: headers.get('x-phase-receipt'),
    model: 'unknown',
    tokensIn: 0,
    tokensOut: 0,
  }
}

/** Read an answer stream to the end, calling `onEvent` for each event. */
export async function readChatStream(
  response: Response,
  onEvent: (event: ChatEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  if (!response.body) {
    throw new Error('The answer did not start.')
  }
  const reader = response.body.getReader()
  const decoder = new TextDecoder()
  const sse = new ChatStreamDecoder()
  const cancel = () => void reader.cancel()
  signal?.addEventListener('abort', cancel)
  try {
    for (;;) {
      const { value, done } = await reader.read()
      if (done) break
      for (const event of sse.push(decoder.decode(value, { stream: true }))) {
        onEvent(event)
      }
      if (signal?.aborted) break
    }
    for (const event of sse.flush()) onEvent(event)
  } finally {
    signal?.removeEventListener('abort', cancel)
    reader.releaseLock()
  }
}
