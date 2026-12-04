# TownCompute for technical users and operators

This guide is for the person who installs, configures, backs up and repairs
TownCompute. It assumes you are comfortable with a terminal, environment
variables, Postgres and HTTP.

It describes the code in this repository on Dec 3 2026. Where a part is not
built, it says so. Today's setup is a developer setup; there are no installers.

## Prerequisites

| Part | Version used | Notes |
| --- | --- | --- |
| Rust | stable | Builds the service. |
| Node.js | 22 | Builds the dashboard. |
| pnpm | 10 | Dashboard package manager. |
| Postgres | 18.6 in the dev setup; 17 in CI | Stores service and LiteLLM data. |
| LiteLLM | 1.112.1 | Installed as a `uv` tool. |
| uv | current | Installs LiteLLM and its Prisma toolchain. |
| LUCID | separate project | Installed or built as-is; AGPL-3.0-or-later. |
| LibreChat | separate project | Members' chat page, installed as-is. |
| MongoDB | current | LibreChat's database. |

You also need a base64-encoded 32-byte encryption key. Generate one without
printing it into shell history if you can:

```sh
openssl rand -base64 32
```

## Ports

| Service | Address |
| --- | --- |
| Postgres | `127.0.0.1:5544` |
| LiteLLM gateway | `127.0.0.1:4100` |
| LUCID (Desktop app / lucidd) | `127.0.0.1:11435` |
| TownCompute service | `127.0.0.1:8090` in the dev setup; code default `127.0.0.1:8080` |
| Dashboard dev server | `127.0.0.1:5173` |
| LibreChat | `127.0.0.1:3091` |
| MongoDB for LibreChat | `127.0.0.1:27018` |

Everything binds to localhost by default. Keep it that way unless you put a TLS
reverse proxy in front.

## Configuration

Configuration lives in `.env` files. They are gitignored. Never commit them, and
never paste real values into a document, ticket or chat.

### TownCompute service

| Variable | Required | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | yes | Postgres connection string for the service. |
| `LITELLM_BASE_URL` | no | Gateway address; default `http://127.0.0.1:4100`. |
| `LITELLM_MASTER_KEY` | yes | Gateway admin key, used to create and inspect keys. |
| `TOWNCOMPUTE_KEY_ENC_KEY` | yes | Base64 32-byte AES key for encrypting stored keys. |
| `TOWNCOMPUTE_APP_TOKEN` | yes | Shared token the chat page presents to the key injector. |
| `BIND_ADDR` | no | Listen address; default `127.0.0.1:8080`. |
| `LITELLM_DEFAULT_MODEL` | no | Model name for new keys; default `lucid-phi4-mini`. |
| `TOWNCOMPUTE_COOKIE_SECURE` | no | Set to `1` to add `Secure` to the session cookie (use behind HTTPS). |

The service applies `service/migrations/` at startup.

### Gateway (LiteLLM)

| Variable | Meaning |
| --- | --- |
| `DATABASE_URL` | Postgres database LiteLLM uses for keys and spend. |
| `LITELLM_MASTER_KEY` | Admin key. Must match the service's value. |
| `LUCID_API_KEY` | Key LiteLLM sends to LUCID for the local model. |
| `PG_SUPERUSER_PASSWORD`, `PG_LITELLM_PASSWORD` | Used when the dev setup creates the cluster and role. |

### LibreChat

| Variable | Meaning |
| --- | --- |
| `HOST`, `PORT` | Listen address and port. |
| `MONGO_URI` | MongoDB connection string. |
| `CREDS_KEY`, `CREDS_IV` | LibreChat's own encryption values. |
| `JWT_SECRET`, `JWT_REFRESH_SECRET` | LibreChat session signing. |
| `TOWNCOMPUTE_APP_TOKEN` | Token sent to the TownCompute injector. |

In LibreChat's model configuration, set the base URL to
`http://127.0.0.1:8090/v1` and the API key to the app token. The chat page also
sends `X-TownCompute-User: <member email>`; the injector uses that header to pick
the member's key.

### Command-line helpers

| Variable | Meaning |
| --- | --- |
| `TOWNCOMPUTE_NEW_STAFF_PASSWORD` | Password for `create-staff`; read from the environment, never argv. |
| `TC_E2E_STAFF_PASSWORD` | Password for the end-to-end test staff account. |

## Setting up each part

The gateway scripts and an example config live in `deploy/dev/`. Copy
`deploy/dev/litellm.yaml.example` to `<gateway root>\litellm.yaml`. Both scripts
take `-Root`, which defaults to the beside-the-repo copy the first developer
setup used. Paths below are the ones that setup used; adjust them for your
machine.

### 1. Postgres

Create a cluster and start it. The dev setup uses a separate data directory so it
does not disturb an existing Postgres.

```powershell
# once, if the cluster does not exist
initdb -D C:\dev\towncompute-pg\data --auth=scram-sha-256

# start
pg_ctl -D C:\dev\towncompute-pg\data -l C:\dev\phase-logs\s2gw\pg.log start
```

Create the roles and databases. Do not put passwords on the command line in a
shared shell.

```sql
CREATE ROLE towncompute LOGIN PASSWORD '...' CREATEDB;
CREATE DATABASE towncompute_dev OWNER towncompute;
CREATE DATABASE towncompute_test OWNER towncompute;
CREATE ROLE litellm LOGIN PASSWORD '...';
CREATE DATABASE litellm OWNER litellm;
```

### 2. LiteLLM 1.112.1

```sh
uv tool install "litellm[proxy,extra-proxy]==1.112.1"
```

LiteLLM 1.112.1 needs two Prisma steps. The start script does them for you; if
you run LiteLLM by hand, do them once:

```powershell
# generate the Prisma client against LiteLLM's schema
cd $env:APPDATA\uv\tools\litellm\Lib\site-packages\litellm_proxy_extras
..\..\Scripts\python.exe -m prisma generate --schema schema.prisma
```

LiteLLM imports `prisma.builder`, but prisma-client-py 0.13 renamed it to
`_builder`. Add a one-line shim at
`%APPDATA%\uv\tools\litellm\Lib\site-packages\prisma\builder.py`:

```python
from prisma._builder import *
from prisma._builder import dumps
```

Run the gateway:

```powershell
$env:PYTHONIOENCODING = 'utf-8'
litellm --config <gateway root>\litellm.yaml --host 127.0.0.1 --port 4100
```

The config defines `lucid-phi4-mini` pointed at `http://127.0.0.1:11435/v1`,
sets `drop_params: true`, and turns on `store_model_in_db` so the dashboard can
add and remove overflow deployments.

### 3. LUCID

Install LUCID Desktop, or build/run `lucidd` from its repo. Use port 11435 to
avoid Ollama's default 11434. LUCID refuses to listen on anything but localhost.

The service start script runs it as:

```powershell
lucidd.exe --mode worker --worker llama-cpp `
  --identity-path <gateway root>\lucid\identity.key `
  --llama-server-binary C:\dev\lucid-runtime\llama-server.exe `
  --model-dir C:\dev\lucid-models `
  --listen-address /ip4/127.0.0.1/tcp/4002 `
  --no-default-bootstrap
```

With `LUCIDD_PORT=11435`, it serves the OpenAI-compatible `/v1` API on 11435.
LUCID also reads model files from the folders Ollama and LM Studio already use;
a custom folder must be added to `model_dirs` in `node.toml`.

### 4. TownCompute service

```sh
cd service
cargo run
```

For the developer setup, set `BIND_ADDR=127.0.0.1:8090` so the dashboard proxy
points at the same place. Migrations run automatically. To create a staff
account without the setup screen:

```sh
TOWNCOMPUTE_NEW_STAFF_PASSWORD='...' \
  cargo run --manifest-path service/Cargo.toml -- \
  create-staff --email you@example.org --name "Your Name"
```

There is also a test-only `reset-test-db` command. It refuses any database whose
name does not contain `test`.

### 5. Dashboard

```sh
cd dashboard
pnpm install
pnpm dev
```

Open http://127.0.0.1:5173. Vite proxies `/auth`, `/admin`, `/setup` and `/v1` to
the service at `TC_SERVICE_URL` (default `http://127.0.0.1:8090`). The proxy
serves the dashboard page for `GET /setup` and forwards `POST /setup` to the
service.

For a production build:

```sh
pnpm build
```

### 6. LibreChat

Install LibreChat as-is. Point its OpenAI-compatible provider at
`http://127.0.0.1:8090/v1`, use the app token as the API key, and arrange for the
member's email to be sent as `X-TownCompute-User`. Run MongoDB for it. The dev
setup used port 3091 because 3090 was already taken.

### 7. Start and stop the stack

```powershell
.\deploy\dev\start-gateway.ps1
.\deploy\dev\stop-gateway.ps1 -KeepPostgres
```

The start script is idempotent: a port already listening is left alone. It
records PIDs under `<gateway root>\run`. The stop script also stops LUCID's
child `llama-server`, which otherwise keeps the port bound.

**Redirect the start script's output to a file; do not pipe it.** LiteLLM prints
a Unicode banner, and the script sets `PYTHONIOENCODING=utf-8` and `PYTHONUTF8=1`
so a redirected file does not crash. Piping can lose that setup and block.

## How a request flows

1. A member sends a chat from LibreChat to the service's `/v1/chat/completions`.
2. The service checks `Authorization: Bearer <app token>` and reads
   `X-TownCompute-User`.
3. It finds that person's active key, decrypts it, and checks the allowance.
4. If the account is over its limit and enforcement is on, it returns HTTP 402
   and forwards nothing.
5. It adds LiteLLM's fallback list (the enabled backup providers, in order) and
   forwards the request to LiteLLM with the member's key. In local-only mode it
   adds no fallbacks and marks the request local-only instead (below).
6. LiteLLM routes to `lucid-phi4-mini`; if that fails, it tries the fallbacks.
7. The service reads the response, saves one `usage_receipts` row and streams the
   answer back. A failed receipt write is logged and never fails the chat.

The injector also handles streaming. If the caller did not ask for usage, the
service asks LiteLLM for it, reads the token counts, then removes the usage-only
chunk so the caller sees the stream it expected.

## Adding backup providers

The dashboard's **Backup AI providers** screen writes to `overflow_providers`.
Each enabled provider becomes a LiteLLM deployment named `overflow-<8 hex>`. The
legacy co-op row kept the name `coop-overflow`.

The LiteLLM model string depends on the type:

| Type | LiteLLM `model` | Other fields |
| --- | --- | --- |
| Inference Co-op | `openai/<model>` | `api_base` = co-op address; API key required |
| Ollama | `ollama_chat/<model>` | `api_base` = Ollama address; key optional |
| OpenAI-compatible | `openai/<model>` | `api_base` = server address; key optional |
| Azure OpenAI | `azure/<deployment>` | `api_base`, `api_version`; API key required |

The service creates or replaces the deployment through LiteLLM's admin API
(`/model/new`, `/model/delete`) and adds the provider names to every active
person key. Removing or disabling a provider removes its name from those keys.

Fallback order is the `priority` column, 1 first. The dashboard's up and down
arrows rewrite it.

## Local-only mode

`org_settings.local_only` (dashboard: **Monthly allowance** → **Settings** →
**Local-only mode**) turns backups off for the whole organization. The env
override `TOWNCOMPUTE_LOCAL_ONLY=1` forces it on for the life of the process and
makes the setting read-only; the API then rejects a request that turns it off.

When it is on:

- The injector adds `"extra_headers": {"x-lucid-local-only": "1"}` to every
  forwarded chat body. LiteLLM's OpenAI provider merges per-request
  `extra_headers` into the provider HTTP call (`litellm/main.py`:
  `headers.update(extra_headers)`), so the header reaches LUCID without editing
  any deployment. LUCID refuses rather than routing to a peer when no on-device
  model is ready ("No on-device chat model is ready for a local-only request.").
- No `fallbacks` are added, even if backup providers are enabled in the table.
- A request whose model is not a LUCID model (`lucid-*` after the instance
  prefix) is refused with HTTP 403 "This organization runs in local-only mode."
- Turning the mode on removes every backup deployment the service owns from
  LiteLLM and drops those names from person keys. The startup sync and the
  five-minute self-check also keep them removed.
- Usage rows record `served_by = 'lucid'` and `x_lucid_routed_via = 'local'`.
- The **Backup AI providers** screen shows "Off: local-only mode" and cannot
  add providers; the API refuses provider create/update too.

The live proof (`service/tests/step11.rs`, `live_busy_local_only`) runs six
parallel requests through the injector against a local LUCID while an enabled
loopback mock backup is registered. It asserts every answer came from LUCID
locally, no non-loopback TCP connection came from the service or LiteLLM, and
the mock got zero requests. Evidence is written to
`C:\dev\phase-logs\s11usy-proof.txt`.

## Allowance engine rules

- Each account has a **join day**: the day of the month it was created.
- The period starts on that day each month. A short month uses its last day.
- `balance = allowance + top-up credit - spend in the period`.
- The monthly allowance renews once per period. Renewal is idempotent.
- Top-up credit does not expire and is added on top of the allowance.
- A reminder is recorded once per period when spend reaches
  `reminder_at_pct` of allowance plus credit, rounded up, and only if spend is
  above zero.
- When the balance reaches zero, grace starts. Cutoff happens when
  `now >= grace_started_at + grace_days`.
- In `enforce` mode a cutoff blocks the request with HTTP 402. In `report_only`
  mode the engine records `would_block` and allows the request.
- Every state change is written to `allowance_decisions`.
- The allowance screen is read-only: it computes state from `usage_receipts` and
  never renews or persists a decision.

Spend source note: the engine's live check can use LiteLLM's per-key lifetime
spend, which is not scoped to the period. The allowance listing uses
`usage_receipts` within the period. Do not treat the two numbers as identical
until the live check is switched to recorded usage.

## Receipts and the four headers

LiteLLM passes these LUCID response headers through. The service saves them with
each usage row. It accepts either the bare name or LiteLLM's `llm_provider-`
prefix.

| Header | Saved as | Meaning |
| --- | --- | --- |
| `X-Lucid-Routed-Via` | `x_lucid_routed_via` | `local` or `peer`. |
| `X-Lucid-Trust-Label` | `x_lucid_trust_label` | The trust label LUCID assigned. |
| `X-Lucid-Receipt-Verified` | `x_lucid_receipt_verified` | Whether the receipt verified. |
| `X-Phase-Receipt` | `x_phase_receipt` | The receipt value. |

`X-Lucid-Receipt-Verified` appears **only on peer-routed requests**. A local
answer has no receipt to verify, so an empty value there is normal and is not an
error.

The service also records `served_by`: the backup provider's label when its base
URL matches, otherwise `overflow` when a fallback was attempted, otherwise
`lucid`.

## Backups

Back up both databases; the service and LiteLLM each have one.

```sh
# service database
pg_dump -h 127.0.0.1 -p 5544 -U towncompute -Fc towncompute_dev > towncompute_dev.dump

# LiteLLM database (keys, budgets, spend)
pg_dump -h 127.0.0.1 -p 5544 -U litellm -Fc litellm > litellm.dump
```

Restore into an empty database:

```sh
pg_restore -h 127.0.0.1 -p 5544 -U towncompute -d towncompute_dev towncompute_dev.dump
```

Back up `.env` files separately and securely. They contain the master key and the
encryption key. Without `TOWNCOMPUTE_KEY_ENC_KEY`, stored person keys cannot be
decrypted.

Test a restore into a scratch database before you rely on the backup.

## Logs

| Part | Where |
| --- | --- |
| Gateway start script | `C:\dev\phase-logs\s2gw\` (`pg.log`, `lucidd.out`, `lucidd.err`, `litellm.out`, `litellm.err`) |
| TownCompute service | standard output; `RUST_LOG` controls the level (default `info`) |
| LiteLLM | its own stdout/stderr, redirected by the start script |
| LibreChat | its own process output |

The service logs a failed receipt write but keeps serving the chat. Check for
`failed to save usage receipt` when Activity looks incomplete.

## Upgrading

1. Back up both databases and the `.env` files.
2. Stop the stack.
3. Update the code and rebuild: `cargo build --release` in `service/`, and
   `pnpm install && pnpm build` in `dashboard/`.
4. Start the service. It applies any new migrations automatically.
5. Keep LiteLLM pinned to 1.112.1 unless you have checked the Prisma steps and
   the response-header behaviour against the new version.
6. Start the rest of the stack and confirm `/health` returns `{"status":"ok"}`.

Do not edit an applied migration. Add a new one.

## Troubleshooting

### LUCID rejects a request with an unknown field

LUCID is not a drop-in replacement for every Ollama client. It rejects the
Ollama-only fields `think`, `keep_alive` and `num_ctx`. LiteLLM's `drop_params`
and the model's `additional_drop_params` cover the standard OpenAI fields, but a
client that sends Ollama-only fields by design still fails.

Concrete case: CivicCast Brief sends `keep_alive` and `think` and is **not
usable** against LUCID today. Its long JSON answer also exceeds LUCID's
8,192-token context. Do not promise this integration until LUCID accepts those
fields or the client stops sending them.

### The gateway start script hangs or crashes on startup

Redirect its output to a file. Do not pipe it. The script sets UTF-8 so LiteLLM's
banner does not crash a redirected stream.

If LiteLLM fails on import, redo the Prisma generate step and confirm the
`prisma/builder.py` shim exists.

### Vite refuses to start a second dev server

Vite 8 allows one dev server per project folder. For a second instance (for
example, an end-to-end run on another port), pass `--bypass-lock`:

```sh
pnpm dev -- --port 5174 --bypass-lock
```

### A key field fills itself with the wrong value

Browsers and password managers sometimes autofill key fields. The provider key
input turns autocomplete off and marks itself with `data-1p-ignore` and
`data-lpignore`. If autofill still wins, clear the field and paste the key
manually. Never let a password manager save a provider key as a login.

### Chats return HTTP 402

The account is over its allowance and grace period in enforce mode. Add credit on
the Monthly allowance screen, or switch the organization to report-only while
you investigate.

### A member gets "user has no key"

The person has no active key, or the `X-TownCompute-User` email does not match a
person. Check People & keys, and check the chat page is sending the member's
email.

### Chats work locally but no receipts show a verified value

Receipt verification only appears on peer-routed requests. Local answers
legitimately have no verified receipt.

### Port 11434 is already in use

Standalone `lucidd` defaults to 11434, the same as Ollama. Run LUCID Desktop on
11435, or stop Ollama first.

### The service is on 8080 but the dashboard cannot reach it

The code default is `127.0.0.1:8080`; the dashboard dev proxy expects 8090. Set
`BIND_ADDR=127.0.0.1:8090`, or set `TC_SERVICE_URL` for the dashboard.

## Security notes

- **Passwords** are hashed with Argon2id. The service never stores a plaintext
  password.
- **Session tokens** are 32 random bytes. Only their SHA-256 hash is stored. The
  cookie is `tc_session`, `HttpOnly`, `SameSite=Strict`, `Path=/`, valid for 8
  hours. Set `TOWNCOMPUTE_COOKIE_SECURE=1` behind HTTPS.
- **Person keys and provider keys** are encrypted with AES-256-GCM and a 12-byte
  nonce. The key is a base64 32-byte value in `TOWNCOMPUTE_KEY_ENC_KEY`. Provider
  rows keep only the last four characters in clear text.
- **Invite and guest tokens** are 32 random bytes; only their SHA-256 hash is
  stored. Staff invites last 7 days and work once.
- **No route returns key material.** The dashboard shows whether a key exists and
  its last four characters, never the key.
- **The injector requires** a Bearer app token and a known `X-TownCompute-User`
  email. Missing or unknown users are refused.
- **Everything binds to localhost.** LUCID refuses non-local addresses. Do not
  expose the service, gateway, database or dashboard directly to a network.
- **Only staff can sign in.** A non-staff account gets the same 401 as a wrong
  password.

## Licensing

TownCompute is licensed under the **GNU Affero General Public License v3.0 or
later** (AGPL-3.0-or-later); see `LICENSE`. For an organization running
TownCompute for its members, that means: you may run, study, change and share
it freely, and if you modify it and offer the modified version to others over a
network, you must offer them your modified source. Running an unmodified copy
for your own members carries no extra obligation. `NOTICE` lists the bundled
and depended-on third-party parts and their licenses.

## What is not built yet

- Guest invite redemption. Codes can be created and listed only.
- A local-only install that forces `X-Lucid-Local-Only` and disables overflow.
- Windows, macOS and Linux installers.
- A member sign-in path for the chat page (for example, library cards).
- Daily metrics and energy estimates in this branch. The step-10 work is not
  merged here.
