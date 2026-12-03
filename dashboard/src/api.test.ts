import { afterEach, describe, expect, it, vi } from 'vitest'
import { api, ApiError, UnauthorizedError } from './api'

function mockFetch(status: number, body: unknown = {}) {
  const fetchMock = vi.fn().mockResolvedValue({
    ok: status >= 200 && status < 300,
    status,
    statusText: status === 200 ? 'OK' : '',
    json: async () => body,
  })
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('api client', () => {
  it('posts sign-in credentials as JSON', async () => {
    const fetchMock = mockFetch(200, {
      id: 'p1',
      display_name: 'Staff',
      email: 'staff@example.test',
      role: 'staff',
    })
    const me = await api.login('staff@example.test', 'secret')
    expect(me.role).toBe('staff')
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/auth/login')
    expect(init.method).toBe('POST')
    expect(init.credentials).toBe('same-origin')
    expect(init.headers).toMatchObject({ 'Content-Type': 'application/json' })
    expect(JSON.parse(String(init.body))).toEqual({
      email: 'staff@example.test',
      password: 'secret',
    })
  })

  it('turns 401 into UnauthorizedError', async () => {
    mockFetch(401, { error: 'unauthorized' })
    await expect(api.people()).rejects.toBeInstanceOf(UnauthorizedError)
  })

  it('surfaces the service error message for other failures', async () => {
    mockFetch(400, { error: 'amount_cents must be positive' })
    const failure = api.topup('acct', 0)
    await expect(failure).rejects.toBeInstanceOf(ApiError)
    await expect(failure).rejects.toThrow('amount_cents must be positive')
  })

  it('encodes the account and limit on the usage query', async () => {
    const fetchMock = mockFetch(200, [])
    await api.usage('a b', 25)
    const [path] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/admin/usage?account_id=a%20b&limit=25')
  })

  it('creates a guest invite with an empty JSON body', async () => {
    const fetchMock = mockFetch(200, {
      id: 'g1',
      code: 'once',
      code_prefix: 'abc',
      invited_by: 's1',
      expires_at: '2026-12-10T00:00:00Z',
    })
    const created = await api.createGuest()
    expect(created.code).toBe('once')
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/admin/guests')
    expect(init.method).toBe('POST')
  })
})
