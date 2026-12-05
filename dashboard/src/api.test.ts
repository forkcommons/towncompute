import { afterEach, describe, expect, it, vi } from 'vitest'
import { api, ApiError, UnauthorizedError } from './api'
import { isTwoStepChallenge } from './types'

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
    expect((me as { role?: string }).role).toBe('staff')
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

  it('returns the two-step challenge instead of a session', async () => {
    mockFetch(200, { two_step_required: true, challenge: 'ch-1' })
    const result = await api.login('staff@example.test', 'secret')
    expect(isTwoStepChallenge(result)).toBe(true)
    if (isTwoStepChallenge(result)) {
      expect(result.challenge).toBe('ch-1')
    }
  })

  it('finishes sign-in with the code and challenge', async () => {
    const fetchMock = mockFetch(200, {
      id: 'p1',
      display_name: 'Staff',
      email: 'staff@example.test',
      role: 'staff',
    })
    await api.twoStep('ch-1', '123456')
    const [path, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/auth/two-step')
    expect(JSON.parse(String(init.body))).toEqual({
      challenge: 'ch-1',
      code: '123456',
    })
  })

  it('keeps minutes left on a lockout refusal', async () => {
    mockFetch(429, {
      error: 'Too many wrong passwords.',
      code: 'locked',
      minutes_left: 12,
    })
    const failure = api.login('member@example.test', 'wrong')
    await expect(failure).rejects.toBeInstanceOf(ApiError)
    await expect(failure).rejects.toMatchObject({ code: 'locked', minutesLeft: 12 })
  })

  it('filters staff activity and builds the CSV address', async () => {
    const fetchMock = mockFetch(200, {
      rows: [],
      page: 1,
      pages: 1,
      total: 0,
    })
    await api.audit({ staffId: 's 1', action: 'sign_in', page: 2 })
    const [path] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/admin/audit?staff_id=s+1&action=sign_in&page=2')
    expect(api.auditCsvUrl({ action: 'sign_in' })).toBe(
      '/admin/audit.csv?action=sign_in',
    )
  })

  it('unlocks a staff member and resets two-step sign-in', async () => {
    const fetchMock = mockFetch(204)
    await api.unlockStaff('p1')
    let [path, init] = fetchMock.mock.calls[0] as [string, RequestInit]
    expect(path).toBe('/admin/staff/p1/unlock')
    expect(init.method).toBe('POST')

    const second = mockFetch(200, { ok: true })
    await api.resetStaffTwoStep('p1')
    const [resetPath] = second.mock.calls[0] as [string, RequestInit]
    expect(resetPath).toBe('/admin/staff/p1/two-step/reset')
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
