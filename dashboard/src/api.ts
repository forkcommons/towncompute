import type {
  AllowanceRow,
  ChatDetail,
  ChatSummary,
  CreatedGuest,
  DailyMetric,
  DownloadProgress,
  MachinesResponse,
  ModelsResponse,
  GuestRow,
  Me,
  MeSummary,
  MemberInvite,
  OverflowInput,
  OverflowProvider,
  OrgSettings,
  OverflowTestResult,
  Person,
  RedeemResult,
  SetupStatus,
  StaffInvite,
  StaffMember,
  ToolKey,
  UsageRow,
} from './types'

/** The service answered 401: the session is gone. */
export class UnauthorizedError extends Error {
  constructor() {
    super('unauthorized')
    this.name = 'UnauthorizedError'
  }
}

/** Any other non-2xx answer from the service. */
export class ApiError extends Error {
  readonly status: number

  constructor(message: string, status: number) {
    super(message)
    this.name = 'ApiError'
    this.status = status
  }
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const response = await fetch(path, {
    credentials: 'same-origin',
    ...init,
    headers: {
      ...(init.body ? { 'Content-Type': 'application/json' } : {}),
      ...init.headers,
    },
  })
  if (response.status === 401) {
    throw new UnauthorizedError()
  }
  if (!response.ok) {
    let message = response.statusText
    try {
      const body = (await response.json()) as { error?: string }
      if (body.error) message = body.error
    } catch {
      // keep the status text
    }
    throw new ApiError(message, response.status)
  }
  if (response.status === 204) {
    return undefined as T
  }
  return (await response.json()) as T
}

export const api = {
  me: () => request<Me>('/auth/me'),

  setupStatus: () => request<SetupStatus>('/setup/status'),

  setup: (input: {
    org_name: string
    name: string
    email: string
    password: string
  }) =>
    request<Me>('/setup', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  acceptInvite: (input: { token: string; name: string; password: string }) =>
    request<Me>('/auth/accept-invite', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  staff: () => request<StaffMember[]>('/admin/staff'),

  inviteStaff: (email: string, role: 'admin' | 'staff') =>
    request<StaffInvite>('/admin/staff', {
      method: 'POST',
      body: JSON.stringify({ email, role }),
    }),

  resetStaff: (id: string) =>
    request<StaffInvite>(`/admin/staff/${id}/reset`, {
      method: 'POST',
      body: '{}',
    }),

  removeStaff: (id: string) =>
    request<void>(`/admin/staff/${id}`, { method: 'DELETE' }),

  login: (email: string, password: string) =>
    request<Me>('/auth/login', {
      method: 'POST',
      body: JSON.stringify({ email, password }),
    }),

  logout: () => request<void>('/auth/logout', { method: 'POST' }),

  acceptMemberInvite: (input: {
    token: string
    name: string
    password: string
  }) =>
    request<Me>('/auth/accept-member-invite', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  meSummary: () => request<MeSummary>('/me'),

  chats: () => request<ChatSummary[]>('/me/chats'),

  createChat: () =>
    request<ChatSummary>('/me/chats', { method: 'POST' }),

  chat: (id: string) => request<ChatDetail>(`/me/chats/${id}`),

  machines: () => request<MachinesResponse>('/admin/machines'),

  models: () => request<ModelsResponse>('/admin/models'),

  setMemberModel: (model: string) =>
    request<{ member_model: string }>('/admin/models/member-model', {
      method: 'PUT',
      body: JSON.stringify({ model }),
    }),

  downloadModel: (model: string) =>
    request<{ state: string; model: string }>('/admin/models/download', {
      method: 'POST',
      body: JSON.stringify({ model }),
    }),

  downloadProgress: () =>
    request<DownloadProgress>('/admin/models/download-progress'),

  people: () => request<Person[]>('/admin/people'),

  inviteMember: (email: string, displayName?: string) =>
    request<MemberInvite>('/admin/members/invite', {
      method: 'POST',
      body: JSON.stringify({ email, display_name: displayName }),
    }),

  createPerson: (displayName: string, email: string) =>
    request<Person>('/admin/people', {
      method: 'POST',
      body: JSON.stringify({ display_name: displayName, email }),
    }),

  orgSettings: () => request<OrgSettings>('/admin/org-settings'),

  saveOrgSettings: (input: Omit<OrgSettings, 'local_only_forced'>) =>
    request<OrgSettings>('/admin/org-settings', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  allowance: () => request<AllowanceRow[]>('/admin/allowance'),

  guests: () => request<GuestRow[]>('/admin/guests'),

  createGuest: () =>
    request<CreatedGuest>('/admin/guests', { method: 'POST', body: '{}' }),

  redeemGuest: (input: { code: string; name: string; email: string }) =>
    request<RedeemResult>('/guest/redeem', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  metrics: (days = 14) =>
    request<DailyMetric[]>(`/admin/metrics?days=${days}`),

  createToolKey: (personId: string) =>
    request<ToolKey>(`/admin/people/${personId}/tool-key`, {
      method: 'POST',
      body: '{}',
    }),

  usage: (accountId: string, limit = 50) =>
    request<UsageRow[]>(
      `/admin/usage?account_id=${encodeURIComponent(accountId)}&limit=${limit}`,
    ),

  createKey: (personId: string, maxBudget = 5) =>
    request<unknown>(`/admin/people/${personId}/key`, {
      method: 'POST',
      body: JSON.stringify({ max_budget: maxBudget }),
    }),

  topup: (accountId: string, amountCents: number) =>
    request<unknown>(`/admin/accounts/${accountId}/topup`, {
      method: 'POST',
      body: JSON.stringify({ amount_cents: amountCents }),
    }),

  overflowProviders: () => request<OverflowProvider[]>('/admin/overflow'),

  createOverflowProvider: (input: OverflowInput) =>
    request<OverflowProvider>('/admin/overflow', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  updateOverflowProvider: (id: string, input: OverflowInput) =>
    request<OverflowProvider>(`/admin/overflow/${id}`, {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  deleteOverflowProvider: (id: string) =>
    request<void>(`/admin/overflow/${id}`, { method: 'DELETE' }),

  orderOverflowProviders: (ids: string[]) =>
    request<OverflowProvider[]>('/admin/overflow/order', {
      method: 'PUT',
      body: JSON.stringify({ ids }),
    }),

  testOverflowProvider: (id: string) =>
    request<OverflowTestResult>(`/admin/overflow/${id}/test`, {
      method: 'POST',
    }),

  /** Streaming answers: the caller reads the SSE body itself. */
  sendMessage: (
    chatId: string,
    body: { content: string; regenerate?: boolean },
    signal?: AbortSignal,
  ) =>
    fetch(`/me/chats/${chatId}/messages`, {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      signal,
    }),

  /** The plain chat route, used when the organization keeps no history. */
  directChat: (body: unknown, signal?: AbortSignal) =>
    fetch('/v1/chat/completions', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
      signal,
    }),
}

/** Turn a refused streaming request into a plain-language message. */
export async function streamError(response: Response): Promise<string> {
  try {
    const body = (await response.json()) as { error?: string }
    if (body.error) return body.error
  } catch {
    // fall through
  }
  return 'Something went wrong. Please try again.'
}
