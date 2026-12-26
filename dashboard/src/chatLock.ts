/**
 * The lock on a member's or guest's saved chats.
 *
 * The browser makes a key pair. The hub gets the public key and seals every
 * saved title, message and source list to it (libsodium's sealed box); only the
 * private key opens them. The private key leaves this browser only in locked
 * form: once under a key made from the password, once under the backup code.
 *
 * libsodium is loaded on first use. `crypto.subtle` is not an option here: the
 * browser hides it on a hub that has no HTTPS.
 */
import type {
  ChatDetail,
  ChatKeyView,
  ChatSummary,
  PasswordLocked,
  RecoveryLocked,
  StoredMessage,
} from './types'

/** Both halves, base64. */
export interface ChatKey {
  publicKey: string
  privateKey: string
}

/** The hub refuses more earlier text than this with one question. */
export const HISTORY_MAX_BYTES = 256 * 1024
export const HISTORY_MAX_MESSAGES = 400

const KDF_OPS = 3
const KDF_MEM = 64 * 1024 * 1024
/** Settings above this would only come from a broken record. */
const KDF_MEM_LIMIT = 1024 * 1024 * 1024

type Sodium = (typeof import('libsodium-wrappers-sumo'))['default']

let loading: Promise<Sodium> | null = null

async function load(): Promise<Sodium> {
  const { default: sodium } = await import('libsodium-wrappers-sumo')
  await sodium.ready
  return sodium
}

function sodiumReady(): Promise<Sodium> {
  loading ??= load().catch((cause: unknown) => {
    // Try again on the next call, for example after a dropped connection.
    loading = null
    throw cause
  })
  return loading
}

function encode(sodium: Sodium, bytes: Uint8Array): string {
  return sodium.to_base64(bytes, sodium.base64_variants.ORIGINAL)
}

function decode(sodium: Sodium, text: string): Uint8Array {
  return sodium.from_base64(text, sodium.base64_variants.ORIGINAL)
}

export async function newChatKey(): Promise<ChatKey> {
  const sodium = await sodiumReady()
  const pair = sodium.crypto_box_keypair()
  return {
    publicKey: encode(sodium, pair.publicKey),
    privateKey: encode(sodium, pair.privateKey),
  }
}

// ------------------------------------------------------------ backup code

/** No I, L, O or U, so a written code is hard to misread. */
const CODE_ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'
/** 28 letters of 5 bits each: 140 random bits. */
const CODE_LENGTH = 28

export function groupCode(code: string): string {
  return code.match(/.{1,4}/g)?.join('-') ?? ''
}

export async function newRecoveryCode(): Promise<string> {
  const sodium = await sodiumReady()
  const bytes = sodium.randombytes_buf(CODE_LENGTH)
  // 256 is a multiple of 32, so every letter is equally likely.
  return groupCode(
    Array.from(bytes, (byte) => CODE_ALPHABET[byte % 32]).join(''),
  )
}

/** Accept spaces, dashes, small letters and the usual look-alikes. */
export function normalizeCode(typed: string): string {
  return typed
    .toUpperCase()
    .replace(/[^0-9A-Z]/g, '')
    .replace(/O/g, '0')
    .replace(/[IL]/g, '1')
}

export function validCode(typed: string): boolean {
  const code = normalizeCode(typed)
  return (
    code.length === CODE_LENGTH &&
    [...code].every((letter) => CODE_ALPHABET.includes(letter))
  )
}

/** The code is 140 random bits, so a fast hash is enough to make a key of it. */
function keyFromCode(sodium: Sodium, code: string): Uint8Array {
  return sodium.crypto_generichash(
    sodium.crypto_secretbox_KEYBYTES,
    `TownCompute chat backup code:${normalizeCode(code)}`,
    null,
  )
}

// ------------------------------------------------------- the locked copies

export async function lockWithPassword(
  key: ChatKey,
  password: string,
): Promise<PasswordLocked> {
  const sodium = await sodiumReady()
  const salt = sodium.randombytes_buf(sodium.crypto_pwhash_SALTBYTES)
  const nonce = sodium.randombytes_buf(sodium.crypto_secretbox_NONCEBYTES)
  const lock = sodium.crypto_pwhash(
    sodium.crypto_secretbox_KEYBYTES,
    password,
    salt,
    KDF_OPS,
    KDF_MEM,
    sodium.crypto_pwhash_ALG_ARGON2ID13,
  )
  return {
    alg: 'argon2id13',
    ops: KDF_OPS,
    mem: KDF_MEM,
    salt: encode(sodium, salt),
    nonce: encode(sodium, nonce),
    data: encode(
      sodium,
      sodium.crypto_secretbox_easy(decode(sodium, key.privateKey), nonce, lock),
    ),
  }
}

export async function lockWithCode(
  key: ChatKey,
  code: string,
): Promise<RecoveryLocked> {
  const sodium = await sodiumReady()
  const nonce = sodium.randombytes_buf(sodium.crypto_secretbox_NONCEBYTES)
  return {
    alg: 'blake2b',
    nonce: encode(sodium, nonce),
    data: encode(
      sodium,
      sodium.crypto_secretbox_easy(
        decode(sodium, key.privateKey),
        nonce,
        keyFromCode(sodium, code),
      ),
    ),
  }
}

/** Open a locked copy, or null when the lock key is wrong. */
function openCopy(
  sodium: Sodium,
  copy: { nonce: string; data: string },
  lock: Uint8Array,
): ChatKey | null {
  try {
    const privateKey = sodium.crypto_secretbox_open_easy(
      decode(sodium, copy.data),
      decode(sodium, copy.nonce),
      lock,
    )
    return {
      privateKey: encode(sodium, privateKey),
      // Worked out here, never taken from the hub.
      publicKey: encode(sodium, sodium.crypto_scalarmult_base(privateKey)),
    }
  } catch {
    return null
  }
}

export async function openWithPassword(
  copy: PasswordLocked,
  password: string,
): Promise<ChatKey | null> {
  const sodium = await sodiumReady()
  if (copy.alg !== 'argon2id13' || copy.mem > KDF_MEM_LIMIT) return null
  const lock = sodium.crypto_pwhash(
    sodium.crypto_secretbox_KEYBYTES,
    password,
    decode(sodium, copy.salt),
    copy.ops,
    copy.mem,
    sodium.crypto_pwhash_ALG_ARGON2ID13,
  )
  return openCopy(sodium, copy, lock)
}

export async function openWithCode(
  copy: RecoveryLocked,
  code: string,
): Promise<ChatKey | null> {
  const sodium = await sodiumReady()
  return openCopy(sodium, copy, keyFromCode(sodium, code))
}

/** True when `publicKey` (from the hub) belongs to this private key. */
export async function keyMatches(
  key: ChatKey,
  publicKey: string,
): Promise<boolean> {
  const sodium = await sodiumReady()
  try {
    const own = sodium.crypto_scalarmult_base(decode(sodium, key.privateKey))
    return encode(sodium, own) === publicKey
  } catch {
    return false
  }
}

// ----------------------------------------------------------- saved chats

/** A saved value did not open with this key. */
export class ChatLockError extends Error {
  readonly code = 'chat_key_changed'
  constructor() {
    super('saved chat text does not open with this key')
    this.name = 'ChatLockError'
  }
}

function openText(sodium: Sodium, key: ChatKey, sealed: string): string {
  try {
    return sodium.to_string(
      sodium.crypto_box_seal_open(
        decode(sodium, sealed),
        decode(sodium, key.publicKey),
        decode(sodium, key.privateKey),
      ),
    )
  } catch {
    throw new ChatLockError()
  }
}

/**
 * Open the locked titles of a chat list. Rows without a lock pass through. A
 * title that does not open is marked, so it cannot hide the other chats.
 */
export async function openTitles(
  rows: ChatSummary[],
  key: ChatKey | null,
): Promise<ChatSummary[]> {
  if (!key || !rows.some((row) => row.sealed)) return rows
  const sodium = await sodiumReady()
  return rows.map((row) => {
    if (!row.sealed) return row
    try {
      return { ...row, title: openText(sodium, key, row.title) }
    } catch {
      return { ...row, title: '', unreadable: true }
    }
  })
}

/** Open every locked message of one chat. */
export async function openMessages(
  chat: ChatDetail,
  key: ChatKey | null,
): Promise<StoredMessage[]> {
  if (!chat.messages.some((message) => message.sealed)) return chat.messages
  if (!key) throw new ChatLockError()
  const sodium = await sodiumReady()
  return chat.messages.map((message) => {
    if (!message.sealed) return message
    return {
      ...message,
      content: openText(sodium, key, message.content),
      sources:
        typeof message.sources === 'string'
          ? (JSON.parse(
              openText(sodium, key, message.sources),
            ) as StoredMessage['sources'])
          : null,
    }
  })
}

export interface HistoryMessage {
  role: 'user' | 'assistant'
  content: string
}

/**
 * The earlier messages to send with a question. The hub cannot read them, so
 * the page does it. For a regenerate the last answer is left out. When a chat
 * is very long the oldest messages are left out.
 */
export function historyFor(
  messages: HistoryMessage[],
  regenerate: boolean,
): HistoryMessage[] {
  let kept = messages.map(({ role, content }) => ({ role, content }))
  if (regenerate) {
    const last = kept.map((message) => message.role).lastIndexOf('assistant')
    if (last !== -1) kept.splice(last, 1)
  }
  const encoder = new TextEncoder()
  let bytes = 0
  let start = kept.length
  while (start > 0 && kept.length - start < HISTORY_MAX_MESSAGES) {
    bytes += encoder.encode(kept[start - 1].content).length
    if (bytes > HISTORY_MAX_BYTES) break
    start -= 1
  }
  if (start > 0) {
    // Begin with a question, not with an answer to something left out.
    while (start < kept.length && kept[start].role === 'assistant') start += 1
    kept = kept.slice(start)
  }
  return kept
}

// ----------------------------------------------- the key in this browser

const KEY_PREFIX = 'tc_chat_key:'
/** A key the hub has not confirmed yet, so a dropped answer cannot lose it. */
const NEW_KEY_PREFIX = 'tc_chat_key_new:'
/** This browser showed a backup code that was not confirmed yet. */
const CODE_SHOWN_PREFIX = 'tc_chat_code_shown:'

/** Used when the browser refuses storage: the key lasts as long as the page. */
const memory = new Map<string, string>()

/** A stored key. `onlyHere` means the hub holds no locked copy of it, so
 * deleting it here ends the chats: a guest without a password. */
type StoredKey = ChatKey & { onlyHere: boolean }

function read(name: string): StoredKey | null {
  let raw: string | null = memory.get(name) ?? null
  try {
    raw = window.localStorage.getItem(name) ?? raw
  } catch {
    // Storage refused.
  }
  if (!raw) return null
  try {
    const value = JSON.parse(raw) as Partial<StoredKey>
    return typeof value.publicKey === 'string' &&
      typeof value.privateKey === 'string'
      ? {
          publicKey: value.publicKey,
          privateKey: value.privateKey,
          onlyHere: value.onlyHere === true,
        }
      : null
  } catch {
    return null
  }
}

function write(name: string, key: ChatKey, onlyHere: boolean) {
  const { publicKey, privateKey } = key
  store(name, JSON.stringify({ publicKey, privateKey, onlyHere }))
}

function store(name: string, raw: string) {
  try {
    window.localStorage.setItem(name, raw)
  } catch {
    memory.set(name, raw)
  }
}

function drop(name: string) {
  memory.delete(name)
  try {
    window.localStorage.removeItem(name)
  } catch {
    // Storage refused, so nothing was saved there.
  }
}

export function saveChatKey(personId: string, key: ChatKey, onlyHere = false) {
  write(KEY_PREFIX + personId, key, onlyHere)
  drop(NEW_KEY_PREFIX + personId)
}

/** Keep a new key until the hub answers. */
export function saveNewChatKey(personId: string, key: ChatKey, onlyHere = false) {
  write(NEW_KEY_PREFIX + personId, key, onlyHere)
}

/** A guest's key whose answer from the hub never came. The hub may already
 * lock chats with it, so it is used again and never replaced. */
export function pendingChatKey(personId: string): ChatKey | null {
  return read(NEW_KEY_PREFIX + personId)
}

/** True when this browser holds this person's only key. */
export function hasOnlyHereKey(personId: string): boolean {
  return [KEY_PREFIX, NEW_KEY_PREFIX].some(
    (prefix) => read(prefix + personId)?.onlyHere === true,
  )
}

/** Whose only key this browser holds, if anyone's. */
export function onlyHereKeyOwner(): string | null {
  for (const name of storedNames()) {
    const prefix = keyPrefix(name)
    if (prefix && read(name)?.onlyHere) return name.slice(prefix.length)
  }
  return null
}

export function codeWasShown(personId: string): boolean {
  const name = CODE_SHOWN_PREFIX + personId
  try {
    return (window.localStorage.getItem(name) ?? memory.get(name)) != null
  } catch {
    return memory.has(name)
  }
}

export function setCodeShown(personId: string, shown: boolean) {
  if (shown) store(CODE_SHOWN_PREFIX + personId, '1')
  else drop(CODE_SHOWN_PREFIX + personId)
}

/** Delete one person's key from this browser. */
export function forgetChatKey(personId: string) {
  drop(KEY_PREFIX + personId)
  drop(NEW_KEY_PREFIX + personId)
}

function storedNames(): string[] {
  const names = [...memory.keys()]
  try {
    names.push(...Object.keys(window.localStorage))
  } catch {
    // Storage refused.
  }
  return names
}

/** True when this browser holds anyone's chat key. */
export function anyChatKey(): boolean {
  return storedNames().some((name) => name.startsWith(KEY_PREFIX))
}

function keyPrefix(name: string): string | undefined {
  return [KEY_PREFIX, NEW_KEY_PREFIX].find((prefix) => name.startsWith(prefix))
}

/** Delete every chat key in this browser, except one person's when named. */
export function forgetChatKeys(exceptPersonId?: string) {
  for (const name of storedNames()) {
    const prefix = keyPrefix(name)
    if (prefix && name.slice(prefix.length) !== exceptPersonId) drop(name)
  }
}

/**
 * The session ended without a sign-out. Keys with a copy on the hub go. A
 * guest's only key stays: the guest may have just accepted a member invite on
 * another device, and nothing else opens those chats. It goes when somebody
 * else signs in here.
 */
export function forgetCopiedChatKeys() {
  for (const name of storedNames()) {
    if (keyPrefix(name) && !read(name)?.onlyHere) drop(name)
  }
}

export type LocalKey =
  | { state: 'none' }
  /** This browser holds a key, but not the one the hub locks chats with. */
  | { state: 'mismatch' }
  | { state: 'ok'; key: ChatKey }

/** Compare the key in this browser with the hub's public key. */
export async function checkLocalKey(
  personId: string,
  view: ChatKeyView,
): Promise<LocalKey> {
  if (!view.public_key) return { state: 'none' }
  const fresh = read(NEW_KEY_PREFIX + personId)
  const saved = read(KEY_PREFIX + personId)
  for (const key of [fresh, saved]) {
    if (key && (await keyMatches(key, view.public_key))) {
      saveChatKey(personId, key, !view.recovery_locked)
      return { state: 'ok', key }
    }
  }
  return { state: saved ? 'mismatch' : 'none' }
}
