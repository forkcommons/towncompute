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

export type ChatEvent =
  | { type: 'delta'; text: string }
  | { type: 'done'; receipt: ChatReceipt }
  | { type: 'error'; message: string }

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
