import { describe, expect, it } from 'vitest'
import { ChatStreamDecoder, parseChatEvent } from './chatStream'

describe('ChatStreamDecoder', () => {
  it('reads OpenAI chunks split across network reads', () => {
    const decoder = new ChatStreamDecoder()
    const events = [
      ...decoder.push('data: {"choices":[{"delta":{"content":"Hel'),
      ...decoder.push(
        'lo"}}]}\n\ndata: {"choices":[{"delta":{"content":" there"}}]}\n\n',
      ),
    ]
    expect(events).toEqual([
      { type: 'delta', text: 'Hello' },
      { type: 'delta', text: ' there' },
    ])
  })

  it('returns the receipt from the final event', () => {
    const decoder = new ChatStreamDecoder()
    const events = decoder.push(
      'data: {"done":true,"receipt_id":"r-1","served_by":"lucid",' +
        '"provider_kind":"lucid","routed_via":"local","model":"phi4-mini:latest",' +
        '"tokens_in":10,"tokens_out":3}\n\n',
    )
    expect(events).toEqual([
      {
        type: 'done',
        receipt: {
          receiptId: 'r-1',
          requestId: null,
          servedBy: 'lucid',
          providerKind: 'lucid',
          routedVia: 'local',
          receiptVerified: null,
          phaseReceipt: null,
          model: 'phi4-mini:latest',
          tokensIn: 10,
          tokensOut: 3,
        },
      },
    ])
  })

  it('turns a plain-language error event into an error', () => {
    expect(
      parseChatEvent('{"error":"The AI is busy right now."}'),
    ).toEqual({ type: 'error', message: 'The AI is busy right now.' })
  })

  it('ignores keep-alives and malformed payloads', () => {
    expect(parseChatEvent('[DONE]')).toBeNull()
    expect(parseChatEvent('not json')).toBeNull()
    expect(parseChatEvent('{"choices":[]}')).toBeNull()
  })
})
