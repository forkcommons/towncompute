# TownCompute architecture

This document describes how the parts fit together, how a request moves through
them, what data is stored, and what is not built yet. It matches the code of
release 0.2.0.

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
        Search["Web search code<br/>plan step and page reader"]
        DB[("Postgres<br/>service data")]
        Lucid["LUCID<br/>local inference"]
        Searx["SearXNG<br/>bundled, loopback only"]
    end

    Peers["Helper computers<br/>LUCID circle"]
    Providers["Backup providers"]
    Web["Public search engines<br/>and web pages"]

    Chat -->|"session cookie or tc_ key"| Service
    Service --> Router
    Service --> Search
    Search -->|"phrases"| Searx
    Searx --> Web
    Search -->|"pages"| Web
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
| Web search | Rust, `service/src/web_search.rs`, called from `service/src/chats.rs` | The plan step, SearXNG queries, the rate limit, the SSRF-guarded page reader and passage picking |
| SearXNG | Python (bundled CPython), pinned commit | Private search server on 127.0.0.1 for the hub; Windows, Linux and macOS installers ship it |
| Router | Rust, in `service/src/router.rs` | Provider order (LUCID first, then enabled backups), field allowlists, fallback on connect error/5xx/timeout, pricing, budget caps |
| LUCID | Rust (separate project, AGPL) | Local and peer inference, signed receipts |
| Postgres | Database | All service data |

One process serves everything. The dashboard talks only to the service; the
service talks to LUCID, to SearXNG and to backup providers directly.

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
    S->>P: Check lockout for the account and the address
    alt Locked
        S-->>D: 429 locked, with the minutes left
        Note over S: The password is not looked at
    else Not locked
        S->>P: Find the staff or member password
        S->>S: Verify the Argon2id hash
        alt Unknown email, wrong password or removed person
            S-->>D: 401 unauthorized
            D-->>A: Show the same error
        else Staff with two-step sign-in
            S-->>D: A short-lived challenge, no session
            A->>D: Enter the 6-digit or recovery code
            D->>S: POST /auth/two-step
            S-->>D: 200 with Set-Cookie tc_session
        else Right password
            S->>P: Insert session with SHA-256 token hash
            S-->>D: 200 with Set-Cookie tc_session
            D-->>A: Staff open the dashboard, members the chat page
        end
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
    Note over S: Refused unless the caller is this computer or on the local network
    S->>S: Validate fields and hash the password
    S->>P: Advisory lock, then re-count staff
    alt No staff yet
        S->>P: Insert admin person, credential, org name
        S->>P: Create session
        S-->>D: 200 with session cookie
        D-->>A: Open the setup wizard as admin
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
    Note over S,P: The guest opens /guest/<code>, enters a name and email, and POST /guest/redeem creates a person with a 200-credit, 60-day allowance and an 8-hour sign-in session
```

### 3.6 Web search and the plan step

When the hub has a SearXNG server (`TOWNCOMPUTE_SEARCH_URL`), every message sent
through the chat page's own route (`POST /me/chats/:id/messages`) first gets a
short plan. A client that calls `/v1/chat/completions` directly gets no search.

```mermaid
flowchart TB
    Q["Member question"]
    Plan["Plan step<br/>one line from a model"]
    Fallback["Keyword rule<br/>no model"]
    No["NO_SEARCH<br/>answer as usual"]
    Yes["SEARCH with one or two phrases"]
    Rate{"Under 30 searches<br/>per minute?"}
    Cache["Ten-minute cache"]
    Searx["SearXNG<br/>127.0.0.1 only"]
    Guard["Page fetch<br/>SSRF guard"]
    Pick["Best short passages<br/>for this request only"]
    Ans["Model answers with [n] citations"]
    Plain["Answer without search"]

    Q --> Plan
    Plan -->|"fails, slow or unreadable"| Fallback
    Plan --> No
    Plan --> Yes
    Fallback --> Yes
    Yes --> Cache
    Cache -->|"miss"| Rate
    Rate -->|"yes"| Searx
    Rate -->|"no"| Plain
    Cache -->|"hit"| Pick
    Searx --> Guard
    Guard --> Pick
    Pick --> Ans
    No --> Plain
```

The plan is one line: `NO_SEARCH`, or `SEARCH:` followed by one or two short
phrases split by a vertical bar. The planner is the member's own model unless
`TOWNCOMPUTE_SEARCH_PLAN_MODEL` names a small one. The plan call goes through
the router to the organization's own AI only (never a backup provider), has a
12-second limit and writes no usage receipt. In local-only
mode the plan step does not run at all.

```mermaid
sequenceDiagram
    autonumber
    participant S as TownCompute service
    participant R as Router
    participant X as SearXNG
    participant W as Web pages
    participant D as LUCID

    S->>R: Plan request, small model if set
    R-->>S: One line plan
    S->>X: Search each phrase, 8 s limit, top 5 results
    X-->>S: Titles, links and snippets
    S->>W: Open up to 3 top pages, SSRF guard on every hop
    W-->>S: Page text, 1.5 MB at most each
    S->>S: Keep the best short passages as untrusted data
    S->>R: Question plus passages
    R->>D: Chat request
    D-->>S: Streamed answer with [n] citations
    S-->>S: Save the answer with titles, links and snippets only
```

Rules in the code:

- The hub makes at most 30 searches per minute in total. A phrase found in the
  ten-minute cache does not count. Over the limit, the answer comes without
  search and the page says so.
- The whole search has a 20-second budget.
- Passages go into this one request only and are never stored. The saved answer
  keeps only the source titles, links and short snippets.
- The page fetch accepts only `http` and `https`, resolves the host once and
  pins the connection to that address, refuses loopback, private, link-local,
  carrier-grade NAT, multicast, unique-local, NAT64 and 6to4 addresses, checks every redirect (at most
  three) the same way and reads only `text/html` and `text/plain`.
- Search phrases leave from the hub's own internet address, through SearXNG's
  public search engines. Local-only mode turns web search off: no plan call,
  no search and no page fetch, and the answer comes without sources. To run
  with no web search at all, keep `TOWNCOMPUTE_SEARCH_URL=` in `hub.env` with
  nothing after it.
- Capacity note: the 72-member load test simulated the search itself. With a
  small planner model, 72 members were answered (slowest 5% took 47 seconds);
  planning on the big model failed about 9% of questions.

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
`encrypted_keys` table is kept but no longer read: person keys are now `tc_`
hashes in `tool_api_keys`.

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
    CHATS {
        uuid id PK
        uuid person_id FK
        text title
        boolean sealed
        timestamptz created_at
        timestamptz updated_at
        timestamptz deleted_at
    }
    CHAT_MESSAGES {
        uuid id PK
        uuid chat_id FK
        text role
        text content
        jsonb sources
        boolean sealed
        timestamptz created_at
        uuid usage_receipt_id FK
    }
    CHAT_KEYS {
        uuid person_id PK
        bytea public_key
        jsonb password_locked
        jsonb recovery_locked
        timestamptz created_at
        timestamptz updated_at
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
    PEOPLE ||--o{ CHATS : saves
    PEOPLE ||--o| CHAT_KEYS : locks_chats_with
    CHATS ||--o{ CHAT_MESSAGES : contains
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
  `energy_factors` table. The default factor is 0.525 Wh per 1,000 output tokens,
  from Husom et al. (arXiv 2407.16893); migration 0032 replaced the older
  placeholder. It is an estimate, not a measurement of this hub.
- `provider_settings` existed in migration 0005 and was dropped in 0006 when the
  ordered `overflow_providers` table replaced it.
- `encrypted_keys` belonged to the old key injector. The service now only
  revokes a removed person's rows in it.
- A removed member or staff member stays as a `removed` person: the email address
  moves to `former_email`, sign-ins, keys and open links end, and the records log
  gets a `member_removed` or `staff_removed` line. The address can be invited
  again, which makes a new, empty account; the old chats stay with the removed
  one. Retention still applies to them.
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
Usage rows then record `served_by = 'lucid'`. Web search is off too: no
plan call, no search and no page fetch, so the answer comes without sources
(see section 3.6). Nothing sent during a chat leaves the machine.

## 7. Deployment view

### One hub computer

The installers (Windows, Linux, macOS) put everything on one computer.

```mermaid
flowchart TB
    subgraph Hub["Hub computer"]
        PG[("Postgres")]
        LU["LUCID 127.0.0.1:11435<br/>peer port TCP 4002"]
        SV["Service and router<br/>port 8090, or the HTTPS port"]
        SX["SearXNG 127.0.0.1:18888<br/>own Python"]
    end
    Users["Staff and members<br/>on the network"]
    Net["Backup providers<br/>over the internet"]
    Web["Public search engines<br/>and web pages"]

    Users -->|"HTTPS or HTTP"| SV
    SV --> PG
    SV -->|"OpenAI /v1"| LU
    SV -->|"search phrases"| SX
    SX --> Web
    SV -->|"page fetch with SSRF guard"| Web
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

### Hub and helpers

```mermaid
flowchart LR
    Hub["Hub computer<br/>service, router, LUCID, SearXNG"]
    M1["Helper 1<br/>LUCID only"]
    M2["Helper 2<br/>LUCID only"]
    M3["Helper 3<br/>LUCID only"]
    Coop["Inference Co-op<br/>overflow"]

    Hub <-->|"signed receipts"| M1
    Hub <-->|"signed receipts"| M2
    Hub <-->|"signed receipts"| M3
    Hub -.->|"fallback"| Coop
```

A helper runs only LUCID and its supervisor: no Postgres, no service, no
dashboard, no web search. It joins with one code made on the hub's **Your
computers** page. LUCID's trusted circle spreads work across the machines the
organization controls. The router only talks to the LUCID on its own machine;
LUCID handles peer routing. This split is why the router does not need to know
the circle.

From 0.1.5 a helper also runs a small update agent. Every 15 minutes
`towncompute-service helper-agent` asks the hub which version it runs
(`GET /helper/target-version`) and reports its own version
(`POST /helper/report`). When the hub is newer, the agent downloads that exact
release from GitHub, checks it against the published `SHA256SUMS.txt` (and the
Authenticode signature on Windows), and installs it. It never goes past the
hub's version and never goes back; a helper stays a helper and keeps its join.
Both hub routes answer only callers on a local network, the tailnet or the same
computer. The agent needs no database and writes to an update log
(`/var/log/towncompute-update.log` on Linux,
`/Library/Logs/TownCompute/update.log` on macOS,
`C:\ProgramData\TownCompute\logs\helper-agent.log` on Windows). A helper on
0.1.4 or older needs one update by hand first.

### Which engine runs

Each installer picks the llama.cpp engine LUCID uses, and writes the choice
into LUCID's settings.

```mermaid
flowchart TB
    Start["Installer or configure run"]
    OS{"Operating system"}
    Win{"NVIDIA driver reports<br/>CUDA 13.5 or newer<br/>and CUDA lists a device?"}
    Lin{"Vulkan loader and<br/>a real GPU found?"}
    Cuda["CUDA engine"]
    Vk["Vulkan engine"]
    Cpu["CPU engine"]
    Metal["Metal engine"]

    Start --> OS
    OS -->|"Windows"| Win
    OS -->|"Linux"| Lin
    OS -->|"macOS Apple Silicon"| Metal
    Win -->|"yes"| Cuda
    Win -->|"no"| Vk
    Lin -->|"yes"| Vk
    Lin -->|"no"| Cpu
```

On Windows the check runs again on every install or configure run, so a driver update can
switch the engine. Linux has no CUDA build.

## 8. Security model

| Asset | Protection |
| --- | --- |
| Staff and member passwords | Argon2id PHC hashes |
| Session tokens | 32 random bytes; only SHA-256 hash stored; `HttpOnly`, `SameSite=Strict`, 8-hour cookie |
| Per-person chat keys | `tc_` + 32 random bytes; only the SHA-256 hash stored in `tool_api_keys` |
| Saved chats of members and guests | Titles, messages and web sources sealed to the person's own X25519 public key (libsodium sealed box) before they are written; the private key is stored only locked, under a key made from the password (Argon2id) and under a backup code. A guest without a password has no copy there: the key stays in the guest's browser until the guest signs out, or until another person signs in over the guest's live session and confirms the warning. Staff chats are plain. Counts and dates stay visible |
| Provider keys | AES-256-GCM with a 32-byte key and 12-byte nonce; provider rows keep only the last four characters in clear text |
| Staff and member invites, guest codes | 32 random bytes; only SHA-256 hash stored; single use; invites last 7 days, guest codes 30 days. An invite link works only while its maker may still make it; accepting one closes the others for that address |
| Chat authentication | Signed-in session cookie (staff, member or guest) or a `tc_` bearer key; the old shared app token and `X-TownCompute-User` header are gone |
| Key material exposure | No route returns a key; the dashboard shows only existence and last four characters |
| Network exposure | `BIND_ADDR` + TLS; HTTP remains available for local development |
| Non-staff access to `/admin` | Member and guest sessions are refused by the staff extractor |
| Web search | SearXNG binds 127.0.0.1 only. Page fetches pass an SSRF guard (http and https only, one DNS lookup pinned to the connection, private and loopback addresses refused, every redirect re-checked). Fetched text goes into one request as untrusted data and is never stored. At most 30 searches per minute hub-wide. |

Trust boundaries:

- **Browser to service:** cookie-authenticated requests; CSRF-safe by
  `SameSite=Strict` cookies plus an `Origin`/`Host` check on state-changing calls.
- **Service to LUCID:** direct HTTP over loopback (or the configured URL).
- **Service to backup providers:** the provider's own key, over the network.

A backup provider sees the prompt in plain text. So does a LUCID peer that serves
a request, including a computer of another organization whose group the hub has
joined, and so does a Strata server on another computer. For a locked chat the page sends the earlier messages with each
question, because the service cannot open them; the service reads them only to
answer. Changed service software could capture new chats: the lock protects what
is saved, in the database and in backups. For material that must not leave the machine, turn on local-only mode:
it tries no fallbacks and marks every request so LUCID stays local. Web search is
off in that mode, so no search phrase leaves the machine either.

## 9. Failure modes

| Failure | Effect | Behaviour |
| --- | --- | --- |
| LUCID down or busy | Local model unavailable | Router tries enabled providers in order |
| All providers fail | No answer | HTTP 503, friendly text; detail only in the log |
| Backup provider over budget | Provider skipped | `router_events` gains `budget_refused`; next provider is tried |
| Backup provider spend cannot be read | Provider skipped (fails closed) | `router_events` gains `budget_unknown`; next provider is tried; local AI still answers |
| Postgres down | Service cannot start or serve | Startup fails; running requests error |
| Receipt write fails | Usage row missing | Logged; the chat still succeeds |
| Spend lookup fails | Allowance check has no spend | Fails closed: HTTP 503 with a plain message; nothing is charged |
| SearXNG down or slow, or no web results | No sources | The answer comes without search and the page says "No web results; answered without search." |
| More than 30 searches in a minute | Search skipped | Same as above; the chat itself is not blocked |
| Plan call fails or cannot be read | No model plan | A keyword rule decides whether to search |
| Account over limit | Cutoff | HTTP 402 in enforce mode; allowed in report-only |
| Guest past the cap | Cutoff | HTTP 402 |
| Bad or unknown `tc_` key | Injector refuses | HTTP 401 |
| No session and no key | Injector refuses | HTTP 401 `sign in to chat` |
| Upstream returns 4xx | Request fails | HTTP 502 with a reference; raw text stays in the log |
| Provider key wrong | That provider fails | Test connection shows the status |

Design choice: a failed receipt write is fail-open so it does not take down
chats. A failed spend lookup is fail-closed for paid providers: a provider with a
monthly budget is skipped for that request (event `budget_unknown`), and the local
AI and providers with no budget still answer. Failures in identity and allowance
enforcement are fail-closed.

## 10. Decisions and why

The design follows the plan in
[docs/community-ai-plan-v3.md](community-ai-plan-v3.md).

| Decision | Why |
| --- | --- |
| Replace the gateway with a small router | Four provider kinds share one OpenAI-style API, so a small module covers routing, fallback, pricing and budget caps. It removes Python, Prisma and a second key system from the installer. |
| Write the service in Rust with Postgres | One binary, strong typing, and the same database the rest of the stack uses. |
| Run LUCID inside TownCompute (a fork with a few fixes) | It already does peer-to-peer inference and signed receipts. We keep our changes small and publish the source. |
| Store keys encrypted, never return them | A database leak should not expose usable gateway keys. |
| Lock members' saved chats with the member's own key | Staff, exports and backups then hold no chat text. Staff chats stay plain because they are work records. |
| Use libsodium in the browser, not the browser's own crypto | Browsers switch their own crypto off on a hub without HTTPS. |
| Port the co-op's allowance model | It is proven in production: join-day renewal, top-up credit, a report-only switch, one reminder, grace, cutoff. |
| Log every allowance decision | Report-only mode is only useful if you can review what enforcement would have done. |
| Fall back inside the service, per request | The service already knows the provider order and each provider's budget, so no external routing layer is needed. |
| Read receipts from response headers | LUCID emits them; saving them with the usage row ties every metered request to evidence. |
| Bind the helper services to localhost | LUCID's control API, Postgres and SearXNG listen on loopback; only the service (and LUCID's peer port) face the network. The hub is meant to run on organization hardware, not as a public service. |
| Bundle a private search server | Public SearXNG instances refuse automated queries, so each hub carries its own with a pinned Python and locked packages. |
| Let a plan step decide when to search | One short model line (or a keyword rule) keeps the model from calling tools; our code does the searching and the reading. |
| Keep the co-op routes as an adapter | Existing clients keep working while the dashboard moves to the general provider list. |

## 11. What is not built yet

| Item | State |
| --- | --- |
| Web search switch for members | Search is automatic; members cannot turn it off. |
| Member sign-in for the chat page | Member password sign-in, invite acceptance and guest sign-in are built. Library-card sign-in is not built. |
| A member-facing dashboard | Members use the chat page only. |
| Scheduled jobs | Built: daily metrics and guest expiry, system status checks, nightly backup, chat retention, staff activity cleanup and a daily update check. A membership sweep and a service sync are not built. |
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
  supported yet.
- Email (invites, resets, alerts) needs SMTP settings; without them the
  dashboard shows the link to copy instead.
- Installers are published on GitHub for Windows, Linux and macOS. The Windows
  installer is Authenticode signed; the macOS package is Developer ID signed and
  notarized. Updates run from Settings > Updates (Linux and macOS install from
  the screen from version 0.1.4, through a root-owned trigger), helpers update
  themselves to their hub's version from 0.1.5, and going back to the previous
  version works on Windows only.
- Web search runs only on the chat page's own route, not for `tc_` key clients,
  and not when the organization keeps no chat history.

## 13. Agent-Ready architecture (post-0.2.0 `main`)

TownCompute implements the [ForkCommons Agent-Ready Standard v1.0](https://github.com/forkcommons/.github/blob/main/docs/AGENT-READY-STANDARD.md) in `service/src/agent_access.rs` (Level 1 in downloadable `v0.2.0` via `install-manifest.json`; Level 3 on `main` ahead of the next release).

```mermaid
flowchart LR
    PublicAgent["Public AI Agent / Crawler"]
    DelegatedAgent["Delegated MCP Agent<br/>(tc_agent_ Bearer token)"]
    AdminBrowser["Human Admin Browser<br/>(tc_session cookie + CSRF + 2FA)"]
    Gate["agent_token_gate middleware<br/>blocks tc_agent_ outside /agent/mcp"]
    Discovery["Public discovery<br/>/robots.txt, /llms.txt,<br/>/api/public/info, /api/public/openapi.json"]
    MCP["POST /agent/mcp<br/>JSON-RPC 2.0, 64 KiB cap,<br/>monotonic rate limit"]
    AdminAPI["/admin/agent-access*<br/>policy, mint, revoke, audit"]
    Sidecar[("agent-access.json<br/>locked, atomic, fail-closed")]
    Mem["In-memory counters<br/>ping_count & rejected_summary"]

    PublicAgent --> Discovery
    DelegatedAgent --> Gate
    Gate -->|"POST /agent/mcp"| MCP
    Gate -.->|"403 human_only_gate<br/>every other route"| AdminAPI
    AdminBrowser --> AdminAPI
    Discovery --> Sidecar
    MCP --> Sidecar
    MCP --> Mem
    AdminAPI --> Sidecar
```

- **Public discovery** obeys `public_agents` (on by default) and `ai_training` (off by default, emitting `ai-train=no`), with polite 60 rpm per-IP rate limiting using `lockout::request_ip`.
- **Hard human-only gate** (`agent_token_gate`) runs before CSRF and two-step checks and rejects any `tc_agent_` Bearer header (case-insensitive, allowing repeated spaces/tabs) on every path except `/agent/mcp`.
- **Delegated MCP** stays off until an admin enables it and mints a scoped token. Only SHA-256 hashes are stored, verified in constant time; reads and writes use an in-process mutex plus cross-process `agent-access.json.lock`.
- **Fail-closed storage:** Corrupt or wrong-typed `agent-access.json` files are copied once to `agent-access.json.corrupt-<unix_ms>-<hash12>` and fail closed (all access off). Mutating writes refuse to overwrite a corrupt file if the backup fails. Transient I/O or metadata errors fail closed and never overwrite valid state from stale memory.
- **No disk-churn floods:** `ping` increments an unattributed in-memory counter, and rejected probes update bounded in-memory counters only.
