# TownCompute architecture

This document describes how the parts fit together, how a request moves through
them, what data is stored, and what is not built yet. It matches the code in this
repository on Dec 4 2026, after redesign step R1.

> **R1 change:** the external LiteLLM gateway is gone. The service now routes
> chats itself, prices tokens from its own `prices` table, issues and checks its
> own `tc_` keys, signs members in with a password, and can serve the dashboard
> and API over HTTPS. Sections below that describe the old gateway are marked or
> replaced.

## 1. Context

TownCompute is the organization-owned layer between members and AI models. It
adds identity, keys, allowances, records, its own chat router and backup routing
on top of a local inference network.

```mermaid
flowchart TB
    Member["Member"]
    Staff["Staff or admin"]
    Org["Organization<br/>town, library, co-op, nonprofit"]
    TownCompute["TownCompute<br/>community AI hub"]
    Local["Local machines<br/>LUCID network"]
    Backup["Backup providers<br/>Inference Co-op, Ollama,<br/>OpenAI-compatible, Azure"]

    Member -->|"chats"| TownCompute
    Staff -->|"runs and configures"| TownCompute
    Org -->|"owns and governs"| TownCompute
    TownCompute -->|"local inference first"| Local
    TownCompute -.->|"fallback"| Backup
```

The organization owns the hub. Members are not customers of a remote AI company;
they are people the organization serves.

## 2. Containers and components

```mermaid
flowchart LR
    subgraph Browser
        Chat["Dashboard and chat page<br/>React + Vite"]
    end

    subgraph Server["Organization server"]
        Service["TownCompute service<br/>Rust, axum"]
        Router["Router<br/>in-process"]
        DB[("Postgres<br/>service data")]
        Lucid["LUCID<br/>local inference"]
    end

    Peers["Trusted peer machines<br/>LUCID circle"]
    Providers["Backup providers"]

    Chat -->|"session cookie or tc_ key"| Service
    Service --> Router
    Router -->|"OpenAI /v1/chat/completions"| Lucid
    Router -.->|"fallback"| Providers
    Service --> DB
    Lucid <-->|"peer routing"| Peers
```

### Components

| Component | Language / stack | Responsibility |
| --- | --- | --- |
| TownCompute service | Rust, axum, sqlx, Postgres, rustls | Staff and member auth, first-run setup, people and accounts, `tc_` keys, allowance engine, chat router, receipts, member `/me` routes, HTTPS and static dashboard |
| Dashboard / chat page | React 19, TypeScript, Vite, react-router | Staff screens plus the member chat page and sign-in |
| Router | Rust, in `service/src/router.rs` | Provider order (LUCID first, then enabled backups), field allowlists, fallback on connect error/5xx/timeout, pricing, budget caps |
| LUCID | Rust (separate project, AGPL) | Local and peer inference, signed receipts |
| Postgres | Database | All service data |

One process serves everything. The dashboard talks only to the service; the
service talks to LUCID and to backup providers directly.

## 3. Request flows

### 3.1 A member chats, answered locally

```mermaid
sequenceDiagram
    autonumber
    participant M as Member
    participant S as TownCompute service
    participant R as Router
    participant D as LUCID local
    participant P as Postgres

    M->>S: POST /v1/chat/completions with the session cookie
    S->>S: Resolve the person and account from the session
    S->>P: Sum this period's spend from usage_receipts
    S->>S: Evaluate allowance
    S->>R: Chat request (LUCID first)
    R->>D: OpenAI-compatible request, fields trimmed to the allowlist
    D-->>R: Answer, token usage and receipt headers
    R-->>S: Answer, served_by, tokens and priced cost
    S->>P: Insert one usage_receipts row
    S-->>M: Stream the answer
```

### 3.2 A member chats, LUCID cannot answer

```mermaid
sequenceDiagram
    autonumber
    participant S as TownCompute service
    participant R as Router
    participant D as LUCID
    participant B as Backup provider

    S->>R: Chat request
    R->>D: Try the local model
    D--xR: Connect error, timeout or 5xx
    R->>B: Try the first enabled provider within its budget
    B-->>R: Answer
    R-->>S: Answer, served_by and receipt headers
    S->>S: Save one receipt with the provider label
```

The router tries providers in priority order and moves on after a connect
error, a timeout or a 5xx. A 4xx is returned to the caller. Local-only mode
never tries a backup provider.

### 3.3 Staff sign-in

```mermaid
sequenceDiagram
    autonumber
    participant A as Staff browser
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Enter email and password
    D->>S: POST /auth/login
    S->>P: Find person and staff credential
    S->>S: Verify Argon2id hash and role = staff
    alt Valid staff
        S->>P: Insert session with SHA-256 token hash
        S-->>D: 200 with Set-Cookie tc_session
        D-->>A: Open Activity
    else Unknown, wrong password or not staff
        S-->>D: 401 unauthorized
        D-->>A: Show the same error
    end
```

### 3.4 First-run setup

```mermaid
sequenceDiagram
    autonumber
    participant A as First admin
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Open the dashboard
    D->>S: GET /setup/status
    S->>P: Count staff credentials
    S-->>D: needs_setup true
    D-->>A: Show the setup screen
    A->>D: Organization name, name, email, password
    D->>S: POST /setup
    S->>S: Validate fields and hash the password
    S->>P: Advisory lock, then re-count staff
    alt No staff yet
        S->>P: Insert admin person, credential, org name
        S->>P: Create session
        S-->>D: 200 with session cookie
        D-->>A: Open Activity as admin
    else Setup already done
        S-->>D: 409 setup is already complete
    end
```

### 3.5 Guest invite

```mermaid
sequenceDiagram
    autonumber
    participant A as Staff
    participant D as Dashboard
    participant S as TownCompute service
    participant P as Postgres

    A->>D: Click Make a guest invite
    D->>S: POST /admin/guests
    S->>S: Generate 32 random bytes
    S->>P: Store SHA-256 hash, inviter and expiry
    S-->>D: Return the plaintext code once
    D-->>A: Show the code in a one-time window
    Note over S,P: The guest opens /guest/<code>, enters a name and email, and POST /guest/redeem creates a person and a 60-day guest session
```

## 4. Data model

The schema comes from `service/migrations/`. `town_settings` and `town_name`
were renamed to `org_settings` and `org_name` in migration 0008; the diagram uses
the current names.

Migrations are forward-only (decision COR-17, Dec 6 2026). The service runs
`sqlx::migrate!` at startup. sqlx records a checksum for each applied
migration and refuses to start if an applied file has changed. So:

- Never edit a migration that is already on `main`. Fix a mistake with a new,
  higher-numbered migration.
- Older migrations (0001-0027) are not safe to run twice. A database restored by
  hand must match a known migration state (its `_sqlx_migrations` table must
  agree with the tables it has) before the service starts.

Migration 0011 (R1) adds `prices`, `member_credentials`, `member_invites` and
`router_events`, adds `usage_receipts.provider_id` and
`overflow_providers.monthly_budget_cents`, and renames
`usage_receipts.request_id` and `overflow_providers.model_name`. The
`encrypted_keys` table is kept but unused: person keys are now `tc_` hashes in
`tool_api_keys`.

```mermaid
erDiagram
    PEOPLE {
        uuid id PK
        text display_name
        text email UK
        text role
        text staff_role
        timestamptz created_at
    }
    ACCOUNTS {
        uuid id PK
        uuid person_id FK
        text kind
        text status
        timestamptz created_at
        timestamptz grace_started_at
        date reminder_sent_period
    }
    ENCRYPTED_KEYS {
        uuid id PK
        uuid account_id FK
        uuid person_id FK
        text litellm_key_alias
        bytea ciphertext
        bytea nonce
        timestamptz created_at
        timestamptz revoked_at
    }
    ALLOWANCE_LOG {
        uuid id PK
        uuid account_id FK
        date period_start
        bigint amount_cents
        text reason
        timestamptz created_at
    }
    CREDIT_LEDGER {
        uuid id PK
        uuid account_id FK
        bigint delta_cents
        text reason
        text ref
        timestamptz created_at
    }
    ALLOWANCE_DECISIONS {
        uuid id PK
        uuid account_id FK
        timestamptz decided_at
        text kind
        jsonb detail
    }
    USAGE_RECEIPTS {
        uuid id PK
        uuid account_id FK
        text request_id UK
        text model
        int tokens_in
        int tokens_out
        numeric spend_cents
        text x_lucid_routed_via
        text x_lucid_trust_label
        text x_lucid_receipt_verified
        text x_phase_receipt
        text served_by
        timestamptz created_at
    }
    GUESTS {
        uuid id PK
        uuid invited_by FK
        text code_hash UK
        timestamptz expires_at
        timestamptz redeemed_at
    }
    DAILY_METRICS {
        date day PK
        bigint requests
        bigint tokens
        numeric spend_cents
        bigint peer_routed
    }
    STAFF_CREDENTIALS {
        uuid person_id PK
        text password_hash
        timestamptz created_at
        timestamptz updated_at
    }
    SESSIONS {
        uuid id PK
        uuid person_id FK
        bytea token_hash UK
        timestamptz created_at
        timestamptz expires_at
        timestamptz revoked_at
    }
    STAFF_INVITES {
        uuid id PK
        bytea token_hash UK
        text email
        text role
        uuid created_by FK
        timestamptz created_at
        timestamptz expires_at
        timestamptz used_at
    }
    ORG_SETTINGS {
        boolean id PK
        bigint monthly_allowance_cents
        text mode
        int reminder_at_pct
        int grace_days
        text org_name
        timestamptz updated_at
    }
    OVERFLOW_PROVIDERS {
        uuid id PK
        text kind
        text label
        text base_url
        text model
        text api_version
        boolean enabled
        int priority
        bytea key_ciphertext
        bytea key_nonce
        text key_last4
        text model_name UK
        uuid updated_by FK
        timestamptz updated_at
    }

    PEOPLE ||--o{ ACCOUNTS : has
    PEOPLE ||--o| STAFF_CREDENTIALS : signs_in_with
    PEOPLE ||--o{ SESSIONS : opens
    PEOPLE ||--o{ STAFF_INVITES : created
    PEOPLE ||--o{ ENCRYPTED_KEYS : holds
    PEOPLE ||--o{ GUESTS : invites
    ACCOUNTS ||--o{ ENCRYPTED_KEYS : owns
    ACCOUNTS ||--o{ ALLOWANCE_LOG : renews
    ACCOUNTS ||--o{ CREDIT_LEDGER : credits
    ACCOUNTS ||--o{ ALLOWANCE_DECISIONS : logs
    ACCOUNTS ||--o{ USAGE_RECEIPTS : records
    OVERFLOW_PROVIDERS }o--o| PEOPLE : updated_by
```

Notes:

- `daily_metrics` is written by the service scheduler once per local day after
  00:05, and the Activity screen reads it. The energy column uses the
  `energy_factors` table; the shipped default factor is a rough placeholder
  (0.3 Wh per 1,000 output tokens) that is not meant for reporting.
- `provider_settings` existed in migration 0005 and was dropped in 0006 when the
  ordered `overflow_providers` table replaced it.
- `encrypted_keys.person_id` is the key used by the injector. Account-level keys
  from step 3 have a null `person_id`.
- A partial unique index allows at most one unrevoked key per person.

## 5. Allowance state machine

The policy is a pure function of account state, organization settings and the
current time. The database layer loads the state, calls the policy, then persists
the result and one row per event in `allowance_decisions`.

```mermaid
stateDiagram-v2
    [*] --> WithinAllowance: period starts, balance > 0
    WithinAllowance --> ReminderSent: spend reaches reminder percent
    ReminderSent --> ReminderSent: more spend, balance > 0
    WithinAllowance --> Grace: balance <= 0
    ReminderSent --> Grace: balance <= 0
    Grace --> WithinAllowance: credit added
    Grace --> Cutoff: grace ends in enforce mode
    Grace --> WouldBlock: grace ends in report only mode
    Cutoff --> WithinAllowance: credit added
    WouldBlock --> WithinAllowance: credit added
    Cutoff --> WithinAllowance: new period
    WouldBlock --> WithinAllowance: new period
```

Rules:

- `balance = allowance + top-up credit - period spend`. Top-up credit does not
  expire, but it is spent only after a period's allowance: spend that went past
  a completed period's allowance is taken out of the top-up once.
- The period starts on the account's join day; a short month uses its last day.
- Renewal happens once per period and is idempotent.
- The reminder fires once per period, at the configured percentage of allowance
  plus credit, rounded up.
- Grace starts at the first evaluation with a balance at or below zero. Cutoff or
  would-block happens when the grace window ends.
- In enforce mode a cutoff returns HTTP 402 and forwards nothing. In report-only
  mode the request continues and `would_block` is recorded.

## 6. Backup providers and the router

Staff edit an ordered list at `/admin/overflow` (the step 8 co-op routes remain
as an adapter over the `kind = 'coop'` row). Saving a provider validates the
kind, URL, model and key rules, seals the key with AES-256-GCM, and stores the
row. There is no deployment to register: the router reads the list on each
request.

Provider request shape by kind:

| Kind | URL | Auth header |
| --- | --- | --- |
| `lucid` | `<lucid_base_url>/chat/completions` | none |
| `coop` | `<base_url>/chat/completions` | `Authorization: Bearer <key>` |
| `ollama` | `<base_url>/chat/completions` | optional bearer key |
| `openai_compatible` | `<base_url>/chat/completions` | optional bearer key |
| `azure_openai` | `<base_url>/openai/deployments/<model>/chat/completions?api-version=` | `api-key: <key>` |

Each provider row has an optional `monthly_budget_cents`. Before the router
uses a backup provider it sums this month's `usage_receipts` for that provider;
at or over the cap the provider is skipped and a `router_events` row of kind
`budget_refused` is written.

Prices live in the `prices` table (`provider_kind`, `model`, credits per 1,000
input and output tokens) with a kind-wide `*` row and a global `*` row. LUCID's
default price is zero but token counts are still recorded. A row stores both
tokens and the priced cost in `spend_cents`.

### Local-only mode

`org_settings.local_only` (or `TOWNCOMPUTE_LOCAL_ONLY=1`, which pins it on)
makes the router add `X-Lucid-Local-Only: 1` to the local request, try no backup
provider, and refuse a model that belongs to a backup provider with HTTP 403.
Usage rows then record `served_by = 'lucid'`. Nothing sent during a chat leaves
the machine.

## 7. Deployment view

### Today: one machine

```mermaid
flowchart TB
    subgraph Machine["One organization machine"]
        PG[("Postgres 5544")]
        LU["LUCID 11435"]
        SV["Service + router<br/>HTTPS 8443"]
    end
    Users["Staff and members<br/>on the local network"]
    Net["Backup providers<br/>over the internet"]

    Users -->|"HTTPS"| SV
    SV --> PG
    SV -->|"OpenAI /v1"| LU
    SV -.-> Net
```

The service serves the built dashboard and the API itself. `BIND_ADDR`,
`TLS_CERT_PATH` and `TLS_KEY_PATH` put it on the network over HTTPS. A hub can
also use an automatic certificate from Let's Encrypt: the setup wizard's HTTPS
step and Settings > HTTPS ask for the public web address and a contact email,
and TownCompute gets the certificate and renews it before it expires. To prove
the address is yours it either adds a DNS TXT record through a Hostinger API
token (dns-01; make the token in Hostinger hPanel and keep it secret, since it
can change DNS records) or answers on port 80 (http-01, which needs port 80 open
from the internet). Start with the Let's Encrypt test server and turn it off
when the test works. Cloudflare and other DNS providers are not supported yet.
Cookies are `Secure` when TLS is on, and cookie-authenticated POSTs with an
`Origin` must match the request's `Host`.
With no TLS paths it listens on plain HTTP, as in the developer setup.

### Later: a circle of machines

```mermaid
flowchart LR
    Hub["Hub machine<br/>service + router + LUCID"]
    M1["Member machine 1<br/>LUCID peer"]
    M2["Member machine 2<br/>LUCID peer"]
    M3["Member machine 3<br/>LUCID peer"]
    Coop["Inference Co-op<br/>overflow"]

    Hub <-->|"signed receipts"| M1
    Hub <-->|"signed receipts"| M2
    Hub <-->|"signed receipts"| M3
    Hub -.->|"fallback"| Coop
```

LUCID's trusted circle spreads work across machines the organization controls.
The router only talks to the LUCID on its own machine; LUCID handles peer
routing. This split is why the router does not need to know the circle.

## 8. Security model

| Asset | Protection |
| --- | --- |
| Staff and member passwords | Argon2id PHC hashes |
| Session tokens | 32 random bytes; only SHA-256 hash stored; `HttpOnly`, `SameSite=Strict`, 8-hour cookie |
| Per-person chat keys | `tc_` + 32 random bytes; only the SHA-256 hash stored in `tool_api_keys` |
| Provider keys | AES-256-GCM with a 32-byte key and 12-byte nonce; provider rows keep only the last four characters in clear text |
| Staff and member invites, guest codes | 32 random bytes; only SHA-256 hash stored; single use; 7-day default |
| Chat authentication | Signed-in session cookie (staff, member or guest) or a `tc_` bearer key; the old shared app token and `X-TownCompute-User` header are gone |
| Key material exposure | No route returns a key; the dashboard shows only existence and last four characters |
| Network exposure | `BIND_ADDR` + TLS; HTTP remains available for local development |
| Non-staff access to `/admin` | Member and guest sessions are refused by the staff extractor |

Trust boundaries:

- **Browser to service:** cookie-authenticated requests; CSRF-safe by
  `SameSite=Strict` cookies plus an `Origin`/`Host` check on state-changing calls.
- **Service to LUCID:** direct HTTP over loopback (or the configured URL).
- **Service to backup providers:** the provider's own key, over the network.

A backup provider sees the prompt in plain text. So does a LUCID peer that serves
a request. For material that must not leave the machine, turn on local-only mode:
it tries no fallbacks and marks every request so LUCID stays local.

## 9. Failure modes

| Failure | Effect | Behaviour |
| --- | --- | --- |
| LUCID down or busy | Local model unavailable | Router tries enabled providers in order |
| All providers fail | No answer | HTTP 503, friendly text; detail only in the log |
| Backup provider over budget | Provider skipped | `router_events` gains `budget_refused`; next provider is tried |
| Postgres down | Service cannot start or serve | Startup fails; running requests error |
| Receipt write fails | Usage row missing | Logged; the chat still succeeds |
| Spend lookup fails | Allowance check has no spend | Treated as 0, so the request is not blocked |
| Account over limit | Cutoff | HTTP 402 in enforce mode; allowed in report-only |
| Guest past the cap | Cutoff | HTTP 402 |
| Bad or unknown `tc_` key | Injector refuses | HTTP 401 |
| No session and no key | Injector refuses | HTTP 401 `sign in to chat` |
| Upstream returns 4xx | Request fails | HTTP 502 with a reference; raw text stays in the log |
| Provider key wrong | That provider fails | Test connection shows the status |

Design choice: failures in bookkeeping (receipts, spend lookup) are fail-open so
they do not take down chats. Failures in identity and allowance enforcement are
fail-closed.

## 10. Decisions and why

The design follows the plan in
[docs/community-ai-plan-v3.md](community-ai-plan-v3.md).

| Decision | Why |
| --- | --- |
| Replace the gateway with a small router | Four provider kinds share one OpenAI-style API, so a small module covers routing, fallback, pricing and budget caps. It removes Python, Prisma and a second key system from the installer. |
| Write the service in Rust with Postgres | One binary, strong typing, and the same database the rest of the stack uses. |
| Run LUCID as-is | It already does peer-to-peer inference and signed receipts. Forking it would add maintenance and licensing work. |
| Store keys encrypted, never return them | A database leak should not expose usable gateway keys. |
| Port the co-op's allowance model | It is proven in production: join-day renewal, top-up credit, a report-only switch, one reminder, grace, cutoff. |
| Log every allowance decision | Report-only mode is only useful if you can review what enforcement would have done. |
| Fall back inside the service, per request | The service already knows the provider order and each provider's budget, so no external routing layer is needed. |
| Read receipts from response headers | LUCID emits them; saving them with the usage row ties every metered request to evidence. |
| Bind everything to localhost | The hub is meant to run on organization hardware, not as a public service. |
| Keep the co-op routes as an adapter | Existing clients keep working while the dashboard moves to the general provider list. |

## 11. What is not built yet

| Item | State |
| --- | --- |
| Installers | Windows: built, tested in Windows Sandbox, not signed or published. Linux (.deb): built and tested in CI, not published. macOS: unsigned `.pkg` built and tested in CI; a signed, notarized copy exists from the signing workflow; none is published. |
| Member sign-in for the chat page | Member password sign-in, invite acceptance and guest sign-in are built. Library-card sign-in is not built. |
| A member-facing dashboard | Members use the chat page only. |
| Scheduled jobs | Membership sweep, service sync and daily snapshot are not in this branch. |
| VS Code Copilot plugin | Plan step 10; not built. |

## 12. Known limits

- Ollama-style clients can use the OpenAI-compatible
  `POST /v1/chat/completions` route. The service accepts the Ollama fields
  `think`, `keep_alive` and `options.num_ctx` instead of rejecting them.
  `think: false` removes reasoning fields and thinking-tag markup from
  the answer; `think: true` (or no `think`) keeps reasoning. `keep_alive` and
  `options.num_ctx` are dropped: LUCID manages model loading and context size
  itself. Ollama's native `/api/chat` route is not served. Clients that call it
  directly, such as CivicCast Brief, must be pointed at the OpenAI-compatible
  route instead.
- `X-Lucid-Receipt-Verified` appears only on peer-routed answers. Local answers
  have no verified receipt.
- The live allowance check and the listing both read period-scoped
  `usage_receipts`.
- Cost figures come from the `prices` table. They are estimates of what a
  provider charges, not an invoice, and the credit unit is still a decision for
  the owner.
- Automatic HTTPS certificates work with Let's Encrypt and, for the DNS
  challenge, only Hostinger. Cloudflare and other DNS providers are not
  supported yet. Email delivery is not built yet.
- The current setup is a developer setup. There is no installer, service manager
  or upgrade path for non-technical operators.
