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

  it('reads the web search event with its numbered sources', () => {
    const decoder = new ChatStreamDecoder()
    const events = decoder.push(
      'data: {"towncompute_web_search":{"status":"ok","sources":[' +
        '{"n":1,"title":"Water report","url":"https://example.org/water"},' +
        '{"n":2,"title":"River levels","url":"https://example.org/river"}]}}\n\n',
    )
    expect(events).toEqual([
      {
        type: 'websearch',
        search: {
          status: 'ok',
          sources: [
            { n: 1, title: 'Water report', url: 'https://example.org/water' },
            { n: 2, title: 'River levels', url: 'https://example.org/river' },
          ],
          queries: [],
          planner: null,
        },
      },
    ])
  })

  it('reads the plan path and the phrases that were searched', () => {
    expect(
      parseChatEvent(
        '{"towncompute_web_search":{"status":"ok","sources":[],' +
          '"queries":["river level","flood warning"],"planner":"model"}}',
      ),
    ).toEqual({
      type: 'websearch',
      search: {
        status: 'ok',
        sources: [],
        queries: ['river level', 'flood warning'],
        planner: 'model',
      },
    })
    expect(
      parseChatEvent(
        '{"towncompute_web_search":{"status":"ok","sources":[],"queries":[],' +
          '"planner":"keywords"}}',
      ),
    ).toEqual({
      type: 'websearch',
      search: { status: 'ok', sources: [], queries: [], planner: 'keywords' },
    })
  })

  it('reads a skipped search and ignores an unknown planner', () => {
    expect(
      parseChatEvent(
        '{"towncompute_web_search":{"status":"skipped","sources":[],' +
          '"queries":[],"planner":"guess"}}',
      ),
    ).toEqual({
      type: 'websearch',
      search: { status: 'skipped', sources: [], queries: [], planner: null },
    })
  })

  it('reads a web search event that found nothing to cite', () => {
    expect(
      parseChatEvent('{"towncompute_web_search":{"status":"limited","sources":[]}}'),
    ).toEqual({
      type: 'websearch',
      search: { status: 'limited', sources: [], queries: [], planner: null },
    })
  })

  it('ignores a web search event with an unknown status', () => {
    expect(
      parseChatEvent('{"towncompute_web_search":{"status":"weird","sources":[]}}'),
    ).toBeNull()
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
