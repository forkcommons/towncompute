import sodium from 'libsodium-wrappers-sumo'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  anyChatKey,
  anyOnlyHereKey,
  checkLocalKey,
  ChatLockError,
  forgetCopiedChatKeys,
  hasOnlyHereKey,
  historyFor,
  HISTORY_MAX_BYTES,
  HISTORY_MAX_MESSAGES,
  keyMatches,
  lockWithCode,
  lockWithPassword,
  newChatKey,
  newRecoveryCode,
  normalizeCode,
  openMessages,
  openTitles,
  openWithCode,
  openWithPassword,
  pendingChatKey,
  saveChatKey,
  saveNewChatKey,
  validCode,
  type ChatKey,
} from './chatLock'
import type { ChatDetail, ChatKeyView, ChatSummary, StoredMessage } from './types'

// The same test key as `chat_lock.rs`, and a box the Rust side sealed with it.
const KEY: ChatKey = {
  publicKey: 'dh2I7IMEE5Gd/p1NHVbxfmU8jJlAgt9bE3uQoK5u33Q=',
  privateKey: 'L605/v1/o+IAqcYm7vWZ5hotBVxIqCiKTn5MS8o5KPg=',
}
const FROM_HUB =
  '7Qiksa7IqLyWQltkH9U28K+sN/BUCSNf2S72zu15kTNpWYXr99YE3WTPign91nEFtGkhPgyWNit4hj5k+jWEs1SaSnXScar4yiM='

function title(text: string, sealed: boolean): ChatSummary {
  return { id: '1', title: text, sealed, created_at: '', updated_at: '' }
}

function stored(content: string, extra: Partial<StoredMessage> = {}): StoredMessage {
  return {
    id: 'm',
    role: 'assistant',
    content,
    created_at: '',
    usage_receipt_id: null,
    served_by: null,
    model: null,
    routed_via: null,
    receipt_verified: null,
    phase_receipt: null,
    request_id: null,
    ...extra,
  }
}

function chatWith(messages: StoredMessage[]): ChatDetail {
  return { ...title('t', false), messages }
}

function view(publicKey: string | null): ChatKeyView {
  return {
    needed: true,
    has_password: true,
    public_key: publicKey,
    password_locked: null,
    recovery_locked: null,
    locked_chats: 0,
  }
}

async function seal(text: string, key: ChatKey): Promise<string> {
  await sodium.ready
  const b64 = sodium.base64_variants.ORIGINAL
  return sodium.to_base64(
    sodium.crypto_box_seal(text, sodium.from_base64(key.publicKey, b64)),
    b64,
  )
}

describe('saved chats', () => {
  it('opens a box the Rust service sealed', async () => {
    const [row] = await openTitles([title(FROM_HUB, true)], KEY)
    expect(row.title).toBe('Sealed on the hub: ¿agua?')
  })

  it('marks a title that does not open and still opens the others', async () => {
    const rows = await openTitles([title('AAAA', true), title(FROM_HUB, true)], KEY)
    expect(rows.map((row) => row.unreadable ?? false)).toEqual([true, false])
    expect(rows[1].title).toBe('Sealed on the hub: ¿agua?')
  })

  it('opens messages and their sources, and leaves plain rows alone', async () => {
    const sources = [{ n: 1, title: 'City', url: 'https://example.test/' }]
    const opened = await openMessages(
      chatWith([
        stored('plain'),
        stored(await seal('locked', KEY), {
          sealed: true,
          sources: await seal(JSON.stringify(sources), KEY),
        }),
      ]),
      KEY,
    )
    expect(opened.map((message) => message.content)).toEqual(['plain', 'locked'])
    expect(opened[1].sources).toEqual(sources)
  })

  it('refuses text locked for another key', async () => {
    const other = await newChatKey()
    const chat = chatWith([stored(await seal('locked', KEY), { sealed: true })])
    await expect(openMessages(chat, other)).rejects.toThrow(ChatLockError)
    await expect(openMessages(chat, null)).rejects.toThrow(ChatLockError)
  })
})

describe('the two locked copies', () => {
  it('open with the right password or code and nothing else', async () => {
    const key = await newChatKey()
    const code = await newRecoveryCode()
    const byPassword = await lockWithPassword(key, 'contraseña larga')
    const byCode = await lockWithCode(key, code)

    expect(await openWithPassword(byPassword, 'contraseña larga')).toEqual(key)
    expect(await openWithPassword(byPassword, 'contraseña larg')).toBeNull()
    expect(await openWithCode(byCode, code.toLowerCase().replace(/-/g, ' '))).toEqual(key)
    expect(await openWithCode(byCode, await newRecoveryCode())).toBeNull()

    const saved = JSON.stringify({ byPassword, byCode })
    for (const secret of [key.privateKey, code, normalizeCode(code), 'contraseña'])
      expect(saved).not.toContain(secret)
    expect(byPassword).toMatchObject({ alg: 'argon2id13', ops: 3, mem: 67108864 })
  })

  it('a new password locks the same key again', async () => {
    const key = await newChatKey()
    const code = await newRecoveryCode()
    const opened = await openWithCode(await lockWithCode(key, code), code)
    const relocked = await lockWithPassword(opened!, 'new password')
    expect(await openWithPassword(relocked, 'new password')).toEqual(key)
    expect(await openWithPassword(relocked, 'old password')).toBeNull()
  })
})

describe('backup code', () => {
  it('has 28 clear letters in groups of four and is never repeated', async () => {
    const codes = await Promise.all(Array.from({ length: 50 }, newRecoveryCode))
    expect(new Set(codes).size).toBe(50)
    for (const code of codes) {
      expect(code).toMatch(/^([0-9A-HJKMNP-TV-Z]{4}-){6}[0-9A-HJKMNP-TV-Z]{4}$/)
      expect(validCode(code)).toBe(true)
    }
  })

  it('forgives look-alike letters but not a missing one', () => {
    expect(normalizeCode(' ol1i-0 ')).toBe('01110')
    expect(validCode('0000-0000-0000-0000-0000-0000-000')).toBe(false)
    expect(validCode('UUUU-0000-0000-0000-0000-0000-0000')).toBe(false)
  })
})

describe('the history sent with a question', () => {
  const user = (content: string) => ({ role: 'user' as const, content })
  const answer = (content: string) => ({ role: 'assistant' as const, content })

  it('leaves out the last answer for a regenerate', () => {
    const chat = [user('a'), answer('b'), user('c'), answer('d')]
    expect(historyFor(chat, false)).toEqual(chat)
    expect(historyFor(chat, true)).toEqual(chat.slice(0, 3))
  })

  it('drops the oldest messages of a very long chat and starts on a question', () => {
    const big = 'é'.repeat(HISTORY_MAX_BYTES / 8)
    const kept = historyFor(
      [user('old'), answer(big), user(big), answer(big), user(big), answer(big)],
      false,
    )
    expect(kept).toHaveLength(4)
    expect(kept[0].role).toBe('user')

    const many = Array.from({ length: HISTORY_MAX_MESSAGES + 51 }, (_, i) =>
      i % 2 ? answer(`${i}`) : user(`${i}`),
    )
    const some = historyFor(many, false)
    expect(some.length).toBeLessThanOrEqual(HISTORY_MAX_MESSAGES)
    expect(some[0].role).toBe('user')
    expect(some.at(-1)).toEqual(many.at(-1))
  })
})

describe('the key in this browser', () => {
  beforeEach(() => {
    const items = new Map<string, string>()
    const storage = {
      getItem: (name: string) => items.get(name) ?? null,
      setItem: (name: string, value: string) => {
        items.set(name, value)
        Object.assign(storage, { [name]: value })
      },
      removeItem: (name: string) => {
        items.delete(name)
        delete (storage as Record<string, unknown>)[name]
      },
    }
    vi.stubGlobal('window', { localStorage: storage })
  })

  it('must belong to the public key the hub has', async () => {
    const key = await newChatKey()
    const other = await newChatKey()
    expect((await checkLocalKey('p', view(key.publicKey))).state).toBe('none')
    saveChatKey('p', key)
    expect(await checkLocalKey('p', view(key.publicKey))).toMatchObject({ state: 'ok', key })
    expect((await checkLocalKey('p', view(other.publicKey))).state).toBe('mismatch')
    expect((await checkLocalKey('p', view(null))).state).toBe('none')
    // The stored public half is not trusted either.
    expect(await keyMatches({ ...key, publicKey: other.publicKey }, other.publicKey)).toBe(false)
  })

  it('survives a lost answer while the key was being stored', async () => {
    const key = await newChatKey()
    saveNewChatKey('p', key, true)
    // The next try finds the same key, so the hub never sees a second one.
    expect(pendingChatKey('p')).toMatchObject(key)
    expect((await checkLocalKey('p', view(key.publicKey))).state).toBe('ok')
    expect(pendingChatKey('p')).toBeNull()
    expect(anyChatKey()).toBe(true)
  })

  it('is deleted when another person signs in, unless it is the only one', async () => {
    const key = await newChatKey()
    saveChatKey('ana', key)
    saveChatKey('ben', key)
    saveChatKey('guest', key, true)
    forgetCopiedChatKeys('ben')
    expect(await state('ana', key)).toBe('none')
    expect(await state('ben', key)).toBe('ok')
    expect(await state('guest', key)).toBe('ok')
  })

  it('outlives an ended session only when the hub has no copy of it', async () => {
    const key = await newChatKey()
    saveChatKey('member', key)
    saveChatKey('guest', key, true)
    expect([hasOnlyHereKey('member'), hasOnlyHereKey('guest')]).toEqual([false, true])
    expect(anyOnlyHereKey()).toBe(true)
    forgetCopiedChatKeys()
    expect(await state('member', key)).toBe('none')
    expect(await state('guest', key)).toBe('ok')
    // The hub has a copy now, so this is no longer the only one.
    const copied = { ...view(key.publicKey), recovery_locked: await lockWithCode(key, 'A') }
    await checkLocalKey('guest', copied)
    expect(anyOnlyHereKey()).toBe(false)
  })

  it('stays in memory when the browser refuses storage', async () => {
    const refuse = () => {
      throw new Error('refused')
    }
    vi.stubGlobal('window', {
      localStorage: { getItem: refuse, setItem: refuse, removeItem: refuse },
    })
    const key = await newChatKey()
    saveChatKey('p', key)
    expect(await state('p', key)).toBe('ok')
    saveChatKey('p', key)
    forgetCopiedChatKeys()
    expect(await state('p', key)).toBe('none')
  })
})

async function state(person: string, key: ChatKey): Promise<string> {
  return (await checkLocalKey(person, view(key.publicKey))).state
}
