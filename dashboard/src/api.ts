import type {
  AcmeSettings,
  AcmeStatus,
  AgentAccessSnapshot,
  AgentPolicy,
  AgentTokenMintResponse,
  AgentTokenRecord,
  AlertEvent,
  AllowanceRow,
  AuditPage,
  BackupCheckResult,
  BackupRow,
  BackupSettings,
  ChatDetail,
  ChatKeyView,
  ChatSummary,
  CreatedGuest,
  DailyMetric,
  DownloadProgress,
  EmailSettings,
  HealthReport,
  EmailTestResult,
  LoginResult,
  LucidActionResult,
  LucidInvitation,
  LucidOverview,
  MachinesResponse,
  ModelsResponse,
  GuestRow,
  Me,
  MeSummary,
  MemberInvite,
  NoticeView,
  AdminNotice,
  PendingInvite,
  ResentInvite,
  OverflowInput,
  OverflowProvider,
  OrgSettings,
  OverflowTestResult,
  Person,
  ProblemReport,
  ProblemReports,
  RedeemResult,
  RecordsAction,
  RecordsLogRow,
  RecordsPreview,
  RecordsSettings,
  PasswordLocked,
  RecoveryLocked,
  SetupStatus,
  SetupWizardState,
  ShareBase,
  StaffInvite,
  StaffMember,
  StrataSettings,
  StrataSettingsInput,
  StrataStatus,
  TestChatResult,
  TwoStepStart,
  TwoStepStatus,
  TlsSaved,
  ToolKey,
  UsageRow,
  CertificateInfo,
  HardwareCheck,
  UpdateCheck,
  UpdateDownload,
  UpdateInstall,
  UpdateStatus,
} from './types'
import type { RoleProgress } from './roleChoice'
import { auditFilters } from './securityHelpers'
import { bundleFileName } from './supportHelpers'

/** The service answered 401: the session is gone. */
export class UnauthorizedError extends Error {
  constructor() {
    super('unauthorized')
    this.name = 'UnauthorizedError'
  }
}

/** Sent when a staff route answers that two-step sign-in must be set up
 * first; the app then opens the screen that does it. */
export const MUST_ENROL_EVENT = 'tc-two-step-setup-required'

/** Any other non-2xx answer from the service. */
export class ApiError extends Error {
  readonly status: number
  /** A stable code the member pages translate themselves, when the service sends one. */
  readonly code: string | null
  /** For a lockout: whole minutes left before another try. */
  readonly minutesLeft: number | null

  constructor(
    message: string,
    status: number,
    code: string | null = null,
    minutesLeft: number | null = null,
  ) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.minutesLeft = minutesLeft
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
    let code: string | null = null
    let minutesLeft: number | null = null
    try {
      const body = (await response.json()) as {
        error?: string
        code?: string
        minutes_left?: number
      }
      if (body.error) message = body.error
      if (body.code) code = body.code
      if (typeof body.minutes_left === 'number') minutesLeft = body.minutes_left
    } catch {
      // keep the status text
    }
    if (code === 'two_step_setup_required') {
      window.dispatchEvent(new Event(MUST_ENROL_EVENT))
    }
    throw new ApiError(message, response.status, code, minutesLeft)
  }
  if (response.status === 204) {
    return undefined as T
  }
  return (await response.json()) as T
}

export const api = {
  me: () => request<Me>('/auth/me'),

  setupStatus: () => request<SetupStatus>('/setup/status'),

  // First run only: make this computer a helper for an existing hub.
  setupBecomeHelper: (joinCode: string) =>
    request<RoleProgress>('/setup/role', {
      method: 'POST',
      body: JSON.stringify({ join_code: joinCode }),
    }),
  setupRoleStatus: () => request<RoleProgress | null>('/setup/role/status'),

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

  setupWizard: () => request<SetupWizardState>('/admin/setup'),

  saveSetup: (input: {
    step?: number
    public_host?: string
    public_port?: number
    contact?: string
    completed?: boolean
  }) =>
    request<SetupWizardState>('/admin/setup', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  checkCertificate: (certPath: string, keyPath: string) =>
    request<CertificateInfo>('/admin/setup/check-cert', {
      method: 'POST',
      body: JSON.stringify({ cert_path: certPath, key_path: keyPath }),
    }),

  saveTls: (input: {
    mode: 'cert' | 'self_signed' | 'none'
    cert_path?: string
    key_path?: string
  }) =>
    request<TlsSaved>('/admin/setup/tls', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  acmeSettings: () => request<AcmeSettings>('/admin/https/acme/settings'),

  saveAcmeSettings: (input: {
    domain: string
    email: string
    challenge: 'http-01' | 'dns-01'
    staging: boolean
    dns_provider: 'hostinger' | null
    dns_zone: string
    /** Omitted or empty keeps the saved token. */
    dns_token: string | null
  }) =>
    request<AcmeSettings>('/admin/https/acme/settings', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  acmeStatus: () => request<AcmeStatus>('/admin/https/acme'),

  issueCertificate: () =>
    request<{ ok: boolean; expires_at: string }>('/admin/https/acme/issue', {
      method: 'POST',
      body: '{}',
    }),

  testChat: (question: string) =>
    request<TestChatResult>('/admin/setup/test-chat', {
      method: 'POST',
      body: JSON.stringify({ question }),
    }),

  acceptInvite: (input: { token: string; name: string; password: string }) =>
    request<LoginResult>('/auth/accept-invite', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  staff: () => request<StaffMember[]>('/admin/staff'),

  inviteStaff: (email: string, role: 'admin' | 'staff', emailInvite = false) =>
    request<StaffInvite>('/admin/staff', {
      method: 'POST',
      body: JSON.stringify({
        email,
        role,
        email_invite: emailInvite,
        invite_base: window.location.origin,
      }),
    }),

  resetStaff: (id: string) =>
    request<StaffInvite>(`/admin/staff/${id}/reset`, {
      method: 'POST',
      body: '{}',
    }),

  removeStaff: (id: string) =>
    request<void>(`/admin/staff/${id}`, { method: 'DELETE' }),

  /**
   * Staff activity, newest first. `GET /admin/audit` and the CSV download share
   * the same filters; the CSV address is opened with a plain link so the
   * browser sends the session cookie.
   */
  audit: (filters: { staffId?: string; action?: string; page?: number } = {}) =>
    request<AuditPage>(`/admin/audit?${auditFilters(filters, true)}`),

  auditCsvUrl: (filters: { staffId?: string; action?: string } = {}) =>
    `/admin/audit.csv?${auditFilters(filters, false)}`,

  login: (email: string, password: string) =>
    request<LoginResult>('/auth/login', {
      method: 'POST',
      body: JSON.stringify({ email, password }),
    }),

  /** Finish a sign-in whose password step succeeded. */
  twoStep: (challenge: string, code: string) =>
    request<Me>('/auth/two-step', {
      method: 'POST',
      body: JSON.stringify({ challenge, code }),
    }),

  twoStepStatus: () => request<TwoStepStatus>('/me/two-step'),

  startTwoStep: () =>
    request<TwoStepStart>('/me/two-step/start', {
      method: 'POST',
      body: '{}',
    }),

  confirmTwoStep: (code: string) =>
    request<{ recovery_codes: string[] }>('/me/two-step/confirm', {
      method: 'POST',
      body: JSON.stringify({ code }),
    }),

  disableTwoStep: (password: string) =>
    request<{ ok: boolean }>('/me/two-step/disable', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),

  resetStaffTwoStep: (id: string) =>
    request<{ ok: boolean }>(`/admin/staff/${id}/two-step/reset`, {
      method: 'POST',
      body: '{}',
    }),

  unlockStaff: (id: string) =>
    request<void>(`/admin/staff/${id}/unlock`, {
      method: 'POST',
      body: '{}',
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

  notice: () => request<NoticeView>('/me/notice'),

  acceptNotice: (version: number) =>
    request<{ accepted_version: number }>('/me/accept-notice', {
      method: 'POST',
      body: JSON.stringify({ version }),
    }),

  adminNotice: () => request<AdminNotice>('/admin/notice'),

  saveNotice: (en: string, es: string) =>
    request<AdminNotice>('/admin/notice', {
      method: 'PUT',
      body: JSON.stringify({ en, es }),
    }),

  pendingInvites: () => request<PendingInvite[]>('/admin/members/invites'),

  resendInvite: (id: string) =>
    request<ResentInvite>(`/admin/members/invites/${id}/resend`, {
      method: 'POST',
      body: JSON.stringify({ invite_base: window.location.origin }),
    }),

  cancelInvite: (id: string) =>
    request<{ ok: boolean }>(`/admin/members/invites/${id}/cancel`, {
      method: 'POST',
    }),

  /** This person's chat lock: the public key and the two locked copies. */
  chatKey: () => request<ChatKeyView>('/me/chat-key'),

  /** Store a new lock. The hub locks every older saved chat with it. */
  createChatKey: (input: {
    public_key: string
    password?: string
    password_locked?: PasswordLocked
    recovery_locked?: RecoveryLocked
  }) =>
    request<{ ok: boolean }>('/me/chat-key', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  checkOwnPassword: (password: string) =>
    request<{ ok: boolean }>('/me/chat-key/password', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),

  /** After a password reset: replace the copy the old password locked. */
  relockChatKey: (input: {
    password: string
    public_key: string
    password_locked: PasswordLocked
    /** Only when the hub has no code copy yet. */
    recovery_locked?: RecoveryLocked
  }) =>
    request<{ ok: boolean }>('/me/chat-key/password', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  /** Delete the locked chats and the lock for good. The hub refuses when its
   * lock is no longer the one this page showed. */
  startOverChatKey: (input: { public_key: string; password?: string }) =>
    request<void>('/me/chat-key/start-over', {
      method: 'POST',
      body: JSON.stringify({ confirm: true, ...input }),
    }),

  chats: () => request<ChatSummary[]>('/me/chats'),

  createChat: () =>
    request<ChatSummary>('/me/chats', { method: 'POST' }),

  chat: (id: string) => request<ChatDetail>(`/me/chats/${id}`),

  /** The saved public address, for building links staff send out. */
  shareBase: () => request<ShareBase>('/admin/share-base'),

  health: () => request<HealthReport>('/admin/health'),

  alerts: () => request<AlertEvent[]>('/admin/alerts'),

  /** Send a "Report a problem" message from any signed-in person. */
  reportProblem: (input: { page: string; message: string; contact_ok: boolean }) =>
    request<{ ok: boolean }>('/feedback', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  problemReports: () => request<ProblemReports>('/admin/reports'),

  openReportCount: () =>
    request<{ open: number }>('/admin/reports/open-count'),

  markReportDone: (id: string) =>
    request<ProblemReport>(`/admin/reports/${id}/done`, {
      method: 'POST',
      body: '{}',
    }),

  backupSettings: () => request<BackupSettings>('/admin/backups/settings'),

  saveBackupSettings: (input: BackupSettings) =>
    request<BackupSettings>('/admin/backups/settings', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  backups: () => request<BackupRow[]>('/admin/backups'),

  runBackup: () =>
    request<BackupRow>('/admin/backups/run', { method: 'POST', body: '{}' }),

  checkBackup: (id: string) =>
    request<BackupCheckResult>(`/admin/backups/${id}/check`, {
      method: 'POST',
      body: '{}',
    }),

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

  // Full LUCID control ("Your machines"). Reads are for any staff member;
  // every change is refused for plain staff.
  lucidOverview: () => request<LucidOverview>('/admin/lucid/overview'),

  saveLucidSettings: (input: Record<string, unknown>) =>
    request<LucidActionResult>('/admin/lucid/settings', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  provideModel: (input: {
    model_name: string
    enable: boolean
    confirm_permission?: boolean
    local_path?: string
  }) =>
    request<LucidActionResult>('/admin/lucid/provide', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  modelFolder: (action: 'add' | 'remove', path: string) =>
    request<LucidActionResult>('/admin/lucid/folders', {
      method: 'POST',
      body: JSON.stringify({ action, path }),
    }),

  createInvitation: (ttl_seconds = 900) =>
    request<LucidInvitation>('/admin/lucid/invitations', {
      method: 'POST',
      body: JSON.stringify({ ttl_seconds }),
    }),

  restartLucid: () =>
    request<{ restart_requested: boolean; message: string }>(
      '/admin/lucid/restart',
      { method: 'POST', body: JSON.stringify({}) },
    ),

  joinCircle: (invitation: string) =>
    request<LucidActionResult>('/admin/lucid/enroll', {
      method: 'POST',
      body: JSON.stringify({ invitation }),
    }),

  refreshProbe: () =>
    request<Record<string, unknown>>('/admin/lucid/probe/refresh', {
      method: 'POST',
      body: JSON.stringify({}),
    }),

  setupRuntime: (action: 'pin_detected' | 'download_pinned') =>
    request<LucidActionResult>('/admin/lucid/runtime/setup', {
      method: 'POST',
      body: JSON.stringify({ action, confirm_permission: true }),
    }),

  rebalanceCluster: () =>
    request<LucidActionResult>('/admin/lucid/cluster/rebalance', {
      method: 'POST',
      body: JSON.stringify({}),
    }),

  planCluster: (input: {
    model_name: string
    total_layers?: number
    size_bytes?: number
    peers: { peer_id: string; available_memory_bytes: number; backend?: string }[]
  }) =>
    request<{ required_memory_bytes: number; signed_plan: unknown }>(
      '/admin/lucid/cluster/plan',
      { method: 'POST', body: JSON.stringify(input) },
    ),

  executeCluster: (input: {
    signed_plan: unknown
    input: string
    job_id?: string
  }) =>
    request<LucidActionResult>('/admin/lucid/cluster/execute', {
      method: 'POST',
      body: JSON.stringify(input),
    }),

  setPeerNickname: (peer_id: string, nickname: string) =>
    request<{ peer_id: string; nickname: string }>(
      `/admin/lucid/peers/${encodeURIComponent(peer_id)}/nickname`,
      { method: 'PUT', body: JSON.stringify({ nickname }) },
    ),

  clearPeerNickname: (peer_id: string) =>
    request<{ peer_id: string; nickname: null }>(
      `/admin/lucid/peers/${encodeURIComponent(peer_id)}/nickname`,
      { method: 'DELETE' },
    ),

  people: (includeRemoved = false) =>
    request<Person[]>(
      `/admin/people${includeRemoved ? '?include_removed=true' : ''}`,
    ),

  inviteMember: (
    email: string,
    displayName?: string,
    emailInvite = false,
  ) =>
    request<MemberInvite>('/admin/members/invite', {
      method: 'POST',
      body: JSON.stringify({
        email,
        display_name: displayName,
        email_invite: emailInvite,
        invite_base: window.location.origin,
      }),
    }),

  emailMemberInvite: (token: string) =>
    request<{ ok: boolean }>('/admin/members/invite/email', {
      method: 'POST',
      body: JSON.stringify({
        token,
        invite_base: window.location.origin,
      }),
    }),

  suspendPerson: (id: string) =>
    request<{ id: string; status: string }>(`/admin/people/${id}/suspend`, {
      method: 'POST',
    }),

  restorePerson: (id: string) =>
    request<{ id: string; status: string }>(`/admin/people/${id}/restore`, {
      method: 'POST',
    }),

  removePerson: (id: string) =>
    request<{ id: string; status: string }>(`/admin/people/${id}/remove`, {
      method: 'POST',
    }),

  emailStatus: () => request<{ configured: boolean }>('/admin/email-status'),

  emailSettings: () => request<EmailSettings>('/admin/email-settings'),

  saveEmailSettings: (input: {
    server: string
    port: number
    security: 'starttls' | 'tls' | 'none'
    username?: string
    password?: string
    from_address: string
    from_name?: string
  }) =>
    request<EmailSettings>('/admin/email-settings', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),

  testEmail: (to: string) =>
    request<EmailTestResult>('/admin/email-settings/test', {
      method: 'POST',
      body: JSON.stringify({ to }),
    }),

  forgotPassword: (email: string) =>
    request<{ ok: boolean }>('/auth/forgot-password', {
      method: 'POST',
      body: JSON.stringify({ email, invite_base: window.location.origin }),
    }),

  resetPassword: (token: string, password: string) =>
    request<{ ok: boolean }>('/auth/reset-password', {
      method: 'POST',
      body: JSON.stringify({ token, password }),
    }),

  /** Is this one-time invite or reset link still usable? */
  checkToken: (token: string, kind: 'staff' | 'member' | 'reset') =>
    request<{ valid: boolean; email?: string; has_lock?: boolean }>('/auth/check-token', {
      method: 'POST',
      body: JSON.stringify({ token, kind }),
    }),

  createPerson: (displayName: string, email: string) =>
    request<Person>('/admin/people', {
      method: 'POST',
      body: JSON.stringify({ display_name: displayName, email }),
    }),

  recordsSettings: () => request<RecordsSettings>('/admin/records/settings'),

  previewRecords: (keepHistory: boolean, retentionDays: number | null) => {
    const query = new URLSearchParams({
      keep_chat_history: keepHistory ? 'true' : 'false',
    })
    if (retentionDays !== null) query.set('retention_days', String(retentionDays))
    return request<RecordsPreview>(`/admin/records/preview?${query.toString()}`)
  },

  saveRecordsSettings: (
    keepHistory: boolean,
    retentionDays: number | null,
    confirm = false,
  ) =>
    request<RecordsSettings & { deleted_chats: number }>(
      '/admin/records/settings',
      {
        method: 'PUT',
        body: JSON.stringify({
          keep_chat_history: keepHistory,
          retention_days: retentionDays,
          confirm,
        }),
      },
    ),

  /** Delete the unlocked chats of people who can no longer sign in. `chats` is
   * the number the page showed; the hub refuses when it changed. */
  deleteUnlockedChats: (chats: number) =>
    request<{ deleted_chats: number }>('/admin/records/unlocked-chats/delete', {
      method: 'POST',
      body: JSON.stringify({ chats, confirm: true }),
    }),

  recordsLog: (action?: RecordsAction) =>
    request<RecordsLogRow[]>(
      `/admin/records/log${action ? `?action=${encodeURIComponent(action)}` : ''}`,
    ),

  /** Download one person's records as a ZIP. The service logs the export. */
  exportPersonRecords: async (
    personId: string,
    reason: string,
  ): Promise<{ blob: Blob; fileName: string }> => {
    const response = await fetch(
      `/admin/people/${personId}/records/export?reason=${encodeURIComponent(reason)}`,
      { credentials: 'same-origin' },
    )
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
    const disposition = response.headers.get('Content-Disposition') ?? ''
    const match = /filename="([^"]+)"/.exec(disposition)
    return {
      blob: await response.blob(),
      fileName: match?.[1] ?? 'records.zip',
    }
  },

  deletePersonChats: (personId: string, reason: string) =>
    request<{ deleted_chats: number }>(
      `/admin/people/${personId}/records/chats`,
      {
        method: 'DELETE',
        body: JSON.stringify({ reason }),
      },
    ),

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

  strataSettings: () => request<StrataSettings>('/admin/settings/strata'),
  saveStrataSettings: (input: StrataSettingsInput) =>
    request<StrataSettings>('/admin/settings/strata', {
      method: 'PUT',
      body: JSON.stringify(input),
    }),
  checkStrata: () =>
    request<StrataStatus>('/admin/settings/strata/check', { method: 'POST' }),

  updateStatus: () => request<UpdateStatus>('/admin/updates'),
  saveUpdateSettings: (check_enabled: boolean) =>
    request<UpdateStatus>('/admin/updates', {
      method: 'PUT',
      body: JSON.stringify({ check_enabled }),
    }),
  checkUpdates: () =>
    request<UpdateCheck>('/admin/updates/check', { method: 'POST', body: '{}' }),
  downloadUpdate: () =>
    request<UpdateDownload>('/admin/updates/download', {
      method: 'POST',
      body: '{}',
    }),
  installUpdate: () =>
    request<UpdateInstall>('/admin/updates/install', {
      method: 'POST',
      body: '{}',
    }),
  revertUpdate: () =>
    request<UpdateInstall>('/admin/updates/revert', {
      method: 'POST',
      body: '{}',
    }),
  hardwareCheck: () => request<HardwareCheck>('/admin/hardware-check'),

  agentAccess: () => request<AgentAccessSnapshot>('/admin/agent-access'),
  saveAgentPolicy: (policy: AgentPolicy) =>
    request<AgentPolicy>('/admin/agent-access/policy', {
      method: 'PUT',
      body: JSON.stringify(policy),
    }),
  mintAgentToken: (input: {
    label: string
    scopes: string[]
    ttl_seconds: number
    rate_limit_rpm: number
  }) =>
    request<AgentTokenMintResponse>('/admin/agent-access/tokens', {
      method: 'POST',
      body: JSON.stringify(input),
    }),
  revokeAgentToken: (id: string) =>
    request<AgentTokenRecord>(`/admin/agent-access/tokens/${id}`, {
      method: 'DELETE',
    }),

  /** The support bundle is a file, not JSON. */
  supportBundle: async (): Promise<{ blob: Blob; filename: string }> => {
    const response = await fetch('/admin/support/bundle', {
      credentials: 'same-origin',
    })
    if (response.status === 401) throw new UnauthorizedError()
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
    return {
      blob: await response.blob(),
      filename: bundleFileName(response.headers.get('Content-Disposition')),
    }
  },

  /** Streaming answers: the caller reads the SSE body itself. */
  sendMessage: (
    chatId: string,
    body: {
      content: string
      regenerate?: boolean
      web_search?: boolean
      lang?: 'en' | 'es'
      /** Locked chats: the earlier messages, which the hub cannot read. */
      history?: { role: 'user' | 'assistant'; content: string }[]
      /** Locked chats: the hub refuses when this is not the key it has. */
      public_key?: string
    },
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

/** Turn a refused streaming request into its message and stable code. */
export async function streamError(response: Response): Promise<{
  message: string
  code: string | null
  resetsAt: string | null
}> {
  try {
    const body = (await response.json()) as {
      error?: string
      code?: string
      resets_at?: string | null
    }
    if (body.error) {
      return {
        message: body.error,
        code: body.code ?? null,
        resetsAt: body.resets_at ?? null,
      }
    }
  } catch {
    // fall through
  }
  return {
    message: 'Something went wrong. Please try again.',
    code: null,
    resetsAt: null,
  }
}
