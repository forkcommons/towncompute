# TownCompute

TownCompute is a community AI utility hub that any organization can run. [A Fork Commons project](https://forkcommons.org/core.html#components). A town,
library, co-op, nonprofit or school can give its members a private chat page
without sending their words to a big AI company. Local machines answer first;
paid backup providers answer only when they cannot.

**Your people. Your computers. Your AI. Your rules.** You do not have to be a town: any group with a shared
purpose can run a hub. The [governance kit](docs/governance/README.md) helps you decide who has a say.

> **Built on LUCID.** TownCompute grew out of [LUCID](https://phasebased.net/),
> Michael Sitarzewski's free, open-source app for private AI on your own
> computers ([source on GitHub](https://github.com/msitarzewski/phase)). LUCID
> gave us the idea for TownCompute. TownCompute uses LUCID inside it to run
> the AI models.
>
> - **Just you, your family or a few friends?** Start with LUCID. Everyone
>   installs the app and joins a private circle with a link. See LUCID's
>   [friends and family guide](https://github.com/msitarzewski/phase/blob/main/docs/friends-and-family-quickstart.md).
> - **One organization whose members should only open a web page?** That is
>   what TownCompute adds on top of LUCID: a chat page, sign-ins, a staff
>   dashboard and a monthly allowance for each person.

**Version 0.2.0 is the latest release** (0.1.2 was the first public one). The project is early. The
service, its own chat router, the staff dashboard, the member chat page and the
seven-step setup wizard work today, and signed installers for Windows, Linux and
macOS are on the [v0.2.0 release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0).
This README says plainly what works today and what does not.

## Download and install

| System | File | Install in one line |
| --- | --- | --- |
| Windows 10 or 11, 64-bit | [TownCompute-Setup-0.2.0.exe](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-Setup-0.2.0.exe) (signed by Scott Converse, Authenticode) | Double-click it, allow the permission prompt, choose **Main hub** or **Helper**. |
| Linux, Ubuntu 24.04 or Debian 12, x86-64 | [towncompute_0.2.0_amd64.deb](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/towncompute_0.2.0_amd64.deb) | `sudo apt-get install -y ./towncompute_0.2.0_amd64.deb` |
| macOS, Apple silicon | [TownCompute-0.2.0-arm64.pkg](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-0.2.0-arm64.pkg) (Developer ID signed, notarized by Apple) | `sudo installer -pkg TownCompute-0.2.0-arm64.pkg -target /` (PostgreSQL is included) |

After the install, open `http://localhost:8090/setup` (Windows) or
`http://<this computer>:8090/setup` (Linux, macOS) and follow the seven-step
setup wizard. The first setup works on the main computer or from the same local
network, not from the internet or over Tailscale. Check your download against
[SHA256SUMS.txt](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/SHA256SUMS.txt) with `sha256sum -c SHA256SUMS.txt
--ignore-missing` (Linux), `shasum -a 256 -c SHA256SUMS.txt --ignore-missing`
(macOS) or `Get-FileHash` (Windows). A computer with 8 GB of memory or less runs
only small models; 20 GB of free disk is advised.

- [Release notes for 0.2.0](docs/releases/v0.2.0.md) and the [CHANGELOG](CHANGELOG.md)
- Guides: [staff, no terminal](docs/manual/01-new-users-non-technical.md) ·
  [operators](docs/manual/02-new-users-technical.md) ·
  [questions and answers](docs/manual/03-faq.md) ·
  [architecture](docs/architecture.md)

<a id="known-limits-in-020"></a>

## Known limits

- A big model split across Windows, Linux and Mac computers together is not
  supported yet. Linux uses its graphics card only through Vulkan, when the
  runtime sees it; split planning runs only on helpers.
- The Mac package is for Apple silicon only; the Linux package is an x86-64
  `.deb` only.
- Web search sends short search phrases to public search engines from the hub's
  address, and is off in local-only mode.
- Capacity numbers come from one load test with simulated web search, on a hub
  with helper computers: with 72 members each asking one question a minute and a
  small planner model, 19 of 20 answers arrived within 47 seconds. With 96
  members, 4.5% of questions failed. A hub without helpers was not tested with
  search. The hub limit is 30 web searches per minute.

| Member chat | Staff dashboard | System status |
| --- | --- | --- |
| ![Member chat page with a streamed answer and the "Answered on" receipt line](docs/img/chat.png) | ![Staff dashboard People screen with members and staff and their status](docs/img/people.png) | ![Staff System status screen checking the database, AI, email, disk, backups and HTTPS](docs/img/status.png) |

## Who it is for

- **Staff and administrators** who run the hub and need to add members, make
  invites, set allowances and watch spending. Start with the
  [non-technical manual](docs/manual/01-new-users-non-technical.md).
- **Operators and developers** who install and run the parts. Start with the
  [technical manual](docs/manual/02-new-users-technical.md).
- **Anyone evaluating the project** who wants the design. Read the
  [architecture document](docs/architecture.md).
- **Organizations planning a trial** can use the [pilot kit](docs/pilot/README.md).

Full manual index: [docs/manual/README.md](docs/manual/README.md).

## What works today

| Part | State |
| --- | --- |
| One sign-in for staff, members and guests; staff land on the dashboard, everyone else on the chat page | Works |
| Member chat page: streamed answers, Markdown, receipt line, chat history, English/Spanish | Works |
| Locked saved chats: only the member or guest can open them, not staff; a backup code for members. Staff chats are not locked | Works |
| Member sign-in: one-time invite link, password, guest code | Works |
| Privacy notice at first sign-in, edited by staff in English and Spanish | Works |
| People: add a member, pending invites, pause, restore, remove; tool keys for apps | Works |
| Guest invites: create, redeem and chat | Works |
| Monthly allowance: renewal, top-up credit, reminder, grace, cutoff, report-only or enforce | Works |
| Backup providers: Inference Co-op, Ollama, OpenAI-compatible, Azure OpenAI, in a priority order | Works in the dashboard and router |
| Local-only mode: no backup providers, every chat stays on the machine | Works |
| Usage receipts with the four LUCID headers | Works |
| Staff dashboard screens: Activity, People, Guest invites, Problem reports, Sign-in security, Monthly allowance, Your computers, Backup AI services, System status, Staff, Staff activity, Settings (with the records log) | Works |
| Your computers: GPU, memory and disk, installed models, choose the model, download another, join other computers | Works |
| System status: checks each part, shows recent alerts, emails staff when something breaks or is fixed | Works when email is set up |
| "Report a problem" for members and staff, with a Problem reports page | Works |
| Backups: nightly copy, **Back up now**, **Check this backup** | Works |
| Settings: open the setup wizard again, Email/SMTP, member notice editor, backups | Works |
| Seven-step setup wizard, with HTTPS from your certificate or a test certificate | Works |
| Local LUCID inference | Works when LUCID is installed |
| Strata, a second engine for very large "mixture of experts" models: attach it on Your computers, with a thinking budget and a fallback to LUCID when it stalls | Works; Strata is a separate program you start yourself (see the [staff manual](docs/manual/01-new-users-non-technical.md#big-models-with-strata)) |
| Web search: automatic, with a Sources list under the answer; the hub's own SearXNG, at most 30 searches a minute | Works on a hub made with an installer, or with `TOWNCOMPUTE_SEARCH_URL` set; local-only mode turns it off |
| Engine choice: CUDA (Windows, NVIDIA driver with CUDA 13.5 or newer) or Vulkan; Vulkan or CPU on Linux; Metal on macOS | Works; picked at install; after an NVIDIA driver update, run the installer again to re-check |
| Daily totals and energy estimates on Activity | Works (energy is an estimate from published measurements, 0.525 Wh per 1,000 answer tokens; Husom et al., arXiv 2407.16893) |
| Automatic HTTPS certificates (ACME) | Works with Let's Encrypt: port 80 (http-01) or Hostinger DNS (dns-01) |
| Records screens: retention setting UI, export, delete on request | Works: Settings > Records, People actions, read-only records log |
| Staff two-factor sign-in, lockout and audit log | Works: Sign-in security screen and the staff activity log |
| Updates from the dashboard | Works |
| Support bundle | Works |
| Windows installer | Works; signed, on the [v0.2.0 release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0) |
| Linux package (.deb, Ubuntu/Debian, x86-64) | Works; on the v0.2.0 release page |
| macOS package (.pkg, Apple Silicon) | Works; Developer ID signed and notarized by Apple; on the v0.2.0 release page |
| Developer setup in `deploy/dev` | Works |

## Not built yet

| Part | State |
| --- | --- |
| Automatic HTTPS with a DNS provider other than Hostinger | Not built; use the port 80 http-01 challenge or Hostinger DNS |
| Library-card sign-in | Not built |

The installers are built from this repository (`deploy\windows\build.ps1`,
`deploy/linux/build-deb.sh`, `deploy/macos/build-pkg.sh`). If you would rather
run the parts by hand, or you are changing the code, use the developer setup
below.

## Try it from source

Most people should use the [installers above](#download-and-install). This
developer setup is for people changing the code. The start and stop scripts are
for Windows. You need Rust, Node 22 with pnpm, PostgreSQL 18, LUCID (`lucidd`)
and llama.cpp (`llama-server`) already installed.

1. **Configure the service.** Create `.env` in the repo root. Variable names:
   `DATABASE_URL`, `TOWNCOMPUTE_KEY_ENC_KEY`, `BIND_ADDR`,
   `TOWNCOMPUTE_DEFAULT_MODEL`, `TOWNCOMPUTE_LUCID_URL`,
   `TOWNCOMPUTE_COOKIE_SECURE`, and optionally `TOWNCOMPUTE_DATA_DIR` and
   `TOWNCOMPUTE_PG_BIN_DIR` for backups, and `TOWNCOMPUTE_SEARCH_URL` (a
   SearXNG server) with `TOWNCOMPUTE_SEARCH_PLAN_MODEL` for web search. Set
   `BIND_ADDR=127.0.0.1:8090`, and point `DATABASE_URL` at
   `127.0.0.1:5544`. Never commit `.env`.

2. **Start Postgres and LUCID.** The first time, make the database folder. In
   PowerShell, from the repo root (use the full path to `initdb.exe` if it is
   not on your `PATH`):

   ```powershell
   initdb -D "$env:LOCALAPPDATA\towncompute-dev\pgdata" -U postgres --auth=scram-sha-256 -W
   .\deploy\dev\start-gateway.ps1
   ```

   The start script makes the folder `%LOCALAPPDATA%\towncompute-dev\models`.
   Put at least one `.gguf` model file in it, then stop with `-KeepPostgres`
   (step 6) and start again: LUCID imports the file when it starts.
   `deploy/models.lock` lists the starter models and where to download them.

   This starts Postgres on `127.0.0.1:5544` and LUCID on `127.0.0.1:11435`. A
   port already listening is left alone. If an installed TownCompute or another
   program already uses one of these ports, give others with `-PgPort`,
   `-LucidPort` and `-P2pPort`, and use the same numbers in `.env`. If a program is not found, the script
   says which one and how to name it. Then, once, create the role and databases
   as shown under
   [Postgres in the technical manual](docs/manual/02-new-users-technical.md#1-postgres).
   [deploy/dev/README.md](deploy/dev/README.md) lists the folders and options.

3. **Run the service.** It applies migrations at startup.

   ```sh
   cd service
   cargo run
   ```

   The code default bind is `127.0.0.1:8080`. The developer setup uses
   port 8090 so the dashboard proxy can point at it.

4. **Create the first staff account.** Open the dashboard and use the first-run
   setup screen (the same screen starts the seven-step setup wizard), or create
   one from the command line:

   ```sh
   TOWNCOMPUTE_NEW_STAFF_PASSWORD='choose-a-password' \
     cargo run --manifest-path service/Cargo.toml -- \
     create-staff --email you@example.org --name "Your Name"
   ```

5. **Run the dashboard.**

   ```sh
   cd dashboard
   pnpm install
   pnpm dev
   ```

   Open http://127.0.0.1:5173. The dev server proxies `/auth`, `/admin`,
   `/setup`, `/me`, `/v1`, `/feedback` and `/guest/redeem` to the service on
   port 8090, so the session cookie stays same-origin.

6. **Stop the stack.** Stop the service and the dashboard with Ctrl+C in their
   terminals. Then stop LUCID:

   ```powershell
   .\deploy\dev\stop-gateway.ps1 -KeepPostgres
   ```

Checks: `cd service && cargo test`, then the database tests with
`cargo test -- --ignored --skip http_01_order_against_pebble` (they need
`TEST_DATABASE_URL`); `cd dashboard && pnpm typecheck && pnpm lint && pnpm test`.
End-to-end tests start their own service and need `TEST_DATABASE_URL` with a
database named `towncompute_test`; see
[dashboard/README.md](dashboard/README.md).

## Agent-Ready Access

TownCompute implements the [ForkCommons Agent-Ready Standard v1.0](https://github.com/forkcommons/.github/blob/main/docs/AGENT-READY-STANDARD.md):

- **Downloadable release `v0.2.0` (Level 1):** Agent-installable via [install-manifest.json](install-manifest.json), signed installers, `SHA256SUMS.txt`, and `GET /health`. All installer download links above remain pinned to `v0.2.0`.
- **Post-0.2.0 `main` (Level 3, ships in the next release):** Adds `/robots.txt` (with `Content-Signal`), `/llms.txt`, `/api/public/info`, `/api/public/openapi.json` (public and health routes only), operator-controlled `POST /agent/mcp` (off by default; scoped `tc_agent_` Bearer tokens), **Settings → Agent access**, and `towncompute-service doctor --json`.
- **Hard human-only gates:** Agent Bearer tokens are blocked (`403 human_only_gate`) from `/admin/*`, `/auth/*`, `/me/*`, and `/setup*` (and every other path outside `/agent/mcp`).
- See [docs/AGENT-API.md](docs/AGENT-API.md) for endpoint details, rate limits, and MCP examples.

## Quick links

- **Release:** [v0.2.0 notes](docs/releases/v0.2.0.md) · [CHANGELOG](CHANGELOG.md)
- **Manual:** [index](docs/manual/README.md) ·
  [for staff, no terminal](docs/manual/01-new-users-non-technical.md) ·
  [for operators](docs/manual/02-new-users-technical.md) ·
  [questions and answers](docs/manual/03-faq.md)
- **Pilot:** [pilot kit](docs/pilot/README.md) ·
  [pilot plan](docs/pilot/pilot-plan-template.md) ·
  [records worksheet](docs/pilot/records-worksheet.md)
- **Design:** [architecture](docs/architecture.md) ·
  [community AI plan](docs/community-ai-plan-v3.md)
- **Security:** report a weakness in private, as [SECURITY.md](SECURITY.md) says
- **Contributing:** open an
  [issue](https://github.com/forkcommons/towncompute/issues) or send a pull
  request
- **License:** [AGPL-3.0-or-later](LICENSE) · [third-party notices](NOTICE)

## Parts

```mermaid
flowchart LR
    Member["Member<br/>chat page"]
    Staff["Staff<br/>dashboard"]
    Service["TownCompute service<br/>Rust + Postgres<br/>router, sign-in, allowance"]
    Local["LUCID on this computer<br/>local machines and peers"]
    Backup["Backup providers<br/>Co-op, Ollama,<br/>OpenAI-compatible, Azure"]
    Search["SearXNG on this computer<br/>web search, loopback only"]

    Member -->|"chat request"| Service
    Staff -->|"manage people,<br/>allowance, providers"| Service
    Service -->|"local first"| Local
    Service -.->|"fallback in order"| Backup
    Service -->|"search phrases"| Search
    Local -.->|"receipt headers"| Service
```

- **LUCID** is Michael Sitarzewski's separate peer-to-peer inference project.
  TownCompute ships a fork of it (commit `d0f55b8`, based on LUCID v0.3.10) with a few fixes. It runs as-is and is licensed AGPL-3.0-or-later. The Windows,
  Linux and macOS installers bundle `lucidd` and its llama.cpp runtime.
- **SearXNG** is the private search server a hub uses for web search. The
  installers bundle a pinned copy with its own Python; it listens on loopback
  only. The service plans each search, reads the pages and shows the sources.
  See [docs/architecture.md](docs/architecture.md).
- **TownCompute service** is the Rust + Postgres backend in `service/`. It owns
  people, accounts, allowances, encrypted keys, chat routing and the receipt
  fields. It routes chats itself; there is no separate gateway.
- **Staff dashboard** and the **member chat page** are one React/TypeScript app
  in `dashboard/`. The service serves the built app, so members and staff use one
  address.
- **LiteLLM** and **LibreChat** were used in earlier versions. The current
  service does not use them.

## Repository layout

```
service/            Rust service (axum, sqlx, Postgres)
  src/              routes, auth, allowance, providers, crypto
  migrations/       SQL migrations, applied at startup
  tests/            integration tests (most need a test database)
dashboard/          React/TypeScript staff dashboard (Vite)
  src/              screens and API client
  e2e/              Playwright tests
docs/               user manual, architecture, pilot kit, release notes and screenshots
  manual/           non-technical, technical and FAQ
  releases/         release notes (v0.1.2 to v0.2.0)
  pilot/            pilot plan, quick-starts, records worksheet, usability test
  architecture.md   diagrams, data model, request flows
deploy/             developer setup scripts and installers
  dev/              start/stop scripts
  windows/          Windows installer build and scripts
  linux/            Linux .deb build
  macos/            macOS .pkg build
  searxng/          pins, settings and locked packages for the bundled search server
  tests/            installer and script tests
CHANGELOG.md        what changed in each release
website/            landing page (static HTML and CSS)
```

## License

TownCompute is free software under the **GNU Affero General Public License
v3.0 or later** (AGPL-3.0-or-later). The full text is in [LICENSE](LICENSE).
If you change TownCompute and let other people use it over a network, the AGPL
requires you to offer them your changed source. [NOTICE](NOTICE) lists the
third-party parts it bundles or depends on and their licenses.

## Credits

The account, allowance, key-injector and guest designs follow the Inference
Cooperative's member portal, as described in
[docs/community-ai-plan-v3.md](docs/community-ai-plan-v3.md). No co-op code was
copied. TownCompute grew out of LUCID, Michael Sitarzewski's project: LUCID
gave us the idea, and it runs the models. Thank you, Michael. Earlier versions used LiteLLM
and LibreChat; the current service routes chats itself and serves its own chat
page.

Built with AI coding assistants; designed, reviewed and tested by people.
