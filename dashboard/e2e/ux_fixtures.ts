// Sample data, a fake SMTP server and a direct-SQL helper for the UX
// screenshot tour. Nothing here is part of the product.
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { createServer, type Server } from 'node:net'
import { join } from 'node:path'
import type { APIRequestContext } from '@playwright/test'
import { browserRequestHeaders } from './helpers'

export const ADMIN = {
  org: 'Riverton Public Library',
  name: 'Dana Whitfield',
  email: 'dana.whitfield@example.test',
  password: 'Riverton-library-2026',
}

export const PASSWORD = 'Riverton-library-2026'

export const STAFF = [
  { name: 'Priya Raman', email: 'priya.raman@example.test' },
  { name: 'Marcus Lee', email: 'marcus.lee@example.test' },
]

export const MEMBERS = [
  'Maria Alvarez',
  'James Okafor',
  'Sofia Martinez',
  'Ethan Chen',
  'Aisha Rahman',
  "Liam O'Connor",
  'Grace Kim',
  'Noah Williams',
  'Elena Petrova',
  'Samuel Adeyemi',
  'Hannah Cohen',
  'Diego Ramirez',
].map((name) => ({
  name,
  email: `${name.toLowerCase().replace(/[^a-z]+/g, '.')}@example.test`,
}))

export const PENDING = [
  { name: 'Olivia Bennett', email: 'olivia.bennett@example.test' },
  { name: 'Tomás Herrera', email: 'tomas.herrera@example.test' },
  { name: 'Ruth Nakamura', email: 'ruth.nakamura@example.test' },
]

export const GUESTS = [
  { name: 'Karen Doyle', email: 'karen.doyle@example.test' },
  { name: 'Ben Foster', email: 'ben.foster@example.test' },
  { name: 'Nora Whitaker', email: 'nora.whitaker@example.test' },
  { name: 'Pavel Novak', email: 'pavel.novak@example.test' },
]

export const POSTGRES_BIN =
  process.env.TOWNCOMPUTE_PG_BIN_DIR ??
  'C:/Users/scott/scoop/apps/postgresql/current/bin'
const PSQL = join(POSTGRES_BIN, process.platform === 'win32' ? 'psql.exe' : 'psql')

/** Run one SQL statement against the throwaway UX database. */
export function runSql(sql: string, databaseUrl: string): string {
  const url = new URL(databaseUrl)
  return execFileSync(
    PSQL,
    [
      '-h',
      url.hostname,
      '-p',
      url.port || '5432',
      '-U',
      url.username,
      '-d',
      url.pathname.replace(/^\//, ''),
      '-tAc',
      sql,
    ],
    {
      env: { ...process.env, PGPASSWORD: decodeURIComponent(url.password) },
      encoding: 'utf8',
      timeout: 60_000,
    },
  ).trim()
}

/** 14 days of daily metrics, so Activity has a realistic chart. */
export function seedUsageHistory(databaseUrl: string): void {
  const rows: string[] = []
  for (let back = 13; back >= 0; back -= 1) {
    const requests = [3, 5, 8, 4, 12, 7, 2, 9, 14, 6, 11, 4, 8, 5][13 - back]
    const tokens = requests * (180 + ((back * 37) % 260))
    const spend = (requests * 0.42).toFixed(2)
    rows.push(
      `(CURRENT_DATE - ${back}, ${requests}, ${tokens}, ${spend}, ${requests % 3})`,
    )
  }
  runSql(
    `INSERT INTO daily_metrics (day, requests, tokens, spend_cents, peer_routed) VALUES ${rows.join(
      ', ',
    )} ON CONFLICT (day) DO UPDATE SET requests = EXCLUDED.requests, \
     tokens = EXCLUDED.tokens, spend_cents = EXCLUDED.spend_cents, \
     peer_routed = EXCLUDED.peer_routed`,
    databaseUrl,
  )
  // The stub prices nothing; give each saved chat a visible spend so the
  // allowance and balance screens have something real to show.
  runSql(`UPDATE usage_receipts SET spend_cents = 250 WHERE spend_cents = 0`, databaseUrl)
}

interface FakeSmtp {
  port: number
  messages: string[]
  close: () => Promise<void>
}

/** A tiny ESMTP server with no TLS and no auth (test only). */
export async function startFakeSmtp(): Promise<FakeSmtp> {
  const messages: string[] = []
  const server: Server = createServer((socket) => {
    socket.setEncoding('utf8')
    socket.write('220 fake-smtp ready\r\n')
    let buffer = ''
    let inData = false
    let message = ''
    socket.on('data', (chunk: string) => {
      buffer += chunk
      let index = buffer.indexOf('\r\n')
      while (index >= 0) {
        const line = buffer.slice(0, index)
        buffer = buffer.slice(index + 2)
        if (inData) {
          if (line === '.') {
            messages.push(message)
            message = ''
            inData = false
            socket.write('250 OK queued\r\n')
          } else {
            message += `${line}\r\n`
          }
        } else {
          const upper = line.toUpperCase()
          if (upper.startsWith('EHLO') || upper.startsWith('HELO')) {
            socket.write('250-fake-smtp\r\n250 SIZE 10485760\r\n')
          } else if (upper.startsWith('MAIL FROM') || upper.startsWith('RCPT TO')) {
            socket.write('250 OK\r\n')
          } else if (upper === 'DATA') {
            inData = true
            socket.write('354 End data with <CR><LF>.<CR><LF>\r\n')
          } else if (upper === 'QUIT') {
            socket.write('221 Bye\r\n')
            socket.end()
          } else {
            socket.write('250 OK\r\n')
          }
        }
        index = buffer.indexOf('\r\n')
      }
    })
  })
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve))
  const address = server.address()
  if (!address || typeof address === 'string') throw new Error('no smtp port')
  return {
    port: address.port,
    messages,
    close: () => new Promise((resolve) => server.close(() => resolve())),
  }
}

async function json<T>(response: { json(): Promise<unknown> }): Promise<T> {
  return (await response.json()) as T
}

/** Accept the current notice in the context's signed-in session. */
async function acceptNotice(request: APIRequestContext): Promise<void> {
  const notice = await json<{ version: number; accepted_version: number | null }>(
    await request.get('/me/notice'),
  )
  if (notice.accepted_version !== notice.version) {
    await request.post('/me/accept-notice', {
      data: { version: notice.version },
      headers: browserRequestHeaders(),
    })
  }
}

/** Create staff, members, paused/removed people, pending invites and guests. */
export async function seedPeople(
  admin: APIRequestContext,
  anon: APIRequestContext,
  inviteBase: string,
): Promise<{ memberIds: Record<string, string>; guestCodes: string[] }> {
  for (const person of STAFF) {
    const invite = await json<{ token: string }>(
      await admin.post('/admin/staff', {
        headers: browserRequestHeaders(),
        data: {
          email: person.email,
          role: 'staff',
          email_invite: false,
          invite_base: inviteBase,
        },
      }),
    )
    await anon.post('/auth/accept-invite', {
      headers: browserRequestHeaders(),
      data: { token: invite.token, name: person.name, password: PASSWORD },
    })
  }

  for (const person of MEMBERS) {
    const invite = await json<{ token: string }>(
      await admin.post('/admin/members/invite', {
        headers: browserRequestHeaders(),
        data: {
          email: person.email,
          display_name: person.name,
          email_invite: false,
          invite_base: inviteBase,
        },
      }),
    )
    await anon.post('/auth/accept-member-invite', {
      headers: browserRequestHeaders(),
      data: { token: invite.token, name: person.name, password: PASSWORD },
    })
    await acceptNotice(anon)
  }

  const people = await json<{ id: string; email: string | null; role: string }[]>(
    await admin.get('/admin/people'),
  )
  const memberIds: Record<string, string> = {}
  for (const person of people) {
    if (person.email) memberIds[person.email] = person.id
  }
  for (const email of [MEMBERS[1].email, MEMBERS[2].email]) {
    await admin.post(`/admin/people/${memberIds[email]}/suspend`, { headers: browserRequestHeaders() })
  }
  await admin.post(`/admin/people/${memberIds[MEMBERS[3].email]}/remove`, { headers: browserRequestHeaders() })

  for (const person of PENDING) {
    await admin.post('/admin/members/invite', {
      headers: browserRequestHeaders(),
      data: {
        email: person.email,
        display_name: person.name,
        email_invite: false,
        invite_base: inviteBase,
      },
    })
  }

  const guestCodes: string[] = []
  for (let index = 0; index < 4; index += 1) {
    const created = await json<{ code: string }>(
      await admin.post('/admin/guests', { data: {}, headers: browserRequestHeaders() }),
    )
    guestCodes.push(created.code)
  }
  await anon.post('/guest/redeem', {
    headers: browserRequestHeaders(),
    data: {
      code: guestCodes[0],
      name: GUESTS[0].name,
      email: GUESTS[0].email,
    },
  })
  await acceptNotice(anon)
  await anon.post('/auth/logout', { headers: browserRequestHeaders() })
  return { memberIds, guestCodes }
}

/** Two backup providers with fake keys. */
export async function seedProviders(admin: APIRequestContext): Promise<void> {
  await admin.post('/admin/overflow', {
    headers: browserRequestHeaders(),
    data: {
      kind: 'coop',
      label: 'Inference Co-op',
      base_url: 'https://gateway.inference.coop/v1',
      model: 'deepseek-flash-green',
      enabled: true,
      api_key: 'sk-ux-fake-coop-1234567890abcd',
    },
  })
  await admin.post('/admin/overflow', {
    headers: browserRequestHeaders(),
    data: {
      kind: 'openai_compatible',
      label: 'County AI gateway',
      base_url: 'https://ai.example.test/v1',
      model: 'gpt-oss-20b',
      enabled: false,
      api_key: 'sk-ux-fake-county-0987654321wxyz',
    },
  })
}

/** The API allows one guest invite per staff member per 30 days; for the
 *  screenshot tour we insert the extra invites directly (test database only). */
export function insertGuestInvite(
  code: string,
  databaseUrl: string,
  daysLeft = 20,
): void {
  const hash = createHash('sha256').update(code.trim()).digest('hex')
  runSql(
    `INSERT INTO guests (invited_by, code_hash, expires_at)      SELECT id, '${hash}', now() + make_interval(days => ${daysLeft})      FROM people WHERE staff_role = 'admin' LIMIT 1`,
    databaseUrl,
  )
}
