# TownCompute for technical users and operators

This guide is for the person who installs, configures, backs up and repairs
TownCompute. It assumes you are comfortable with a terminal, environment
variables, Postgres and HTTP.

It describes the code in this repository on Dec 31 2026 (release 0.2.0).
Where a part is not built, it says so.

## Download TownCompute 0.2.0

Version 0.2.0 is the latest release. (0.1.2 was the first public release.)
Everything is on the
[release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0).
Pick the file for the computer that will run the hub (or help it):

| Computer | File | Notes |
| --- | --- | --- |
| Windows 10 or 11, 64-bit | [TownCompute-Setup-0.2.0.exe](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-Setup-0.2.0.exe) | Signed by Scott Converse (Authenticode). See [Windows installer](#windows-installer). |
| Ubuntu 24.04 or Debian 12, x86-64 | [towncompute_0.2.0_amd64.deb](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/towncompute_0.2.0_amd64.deb) | See [Linux package](#linux-package-deb). |
| macOS, Apple silicon | [TownCompute-0.2.0-arm64.pkg](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-0.2.0-arm64.pkg) | Developer ID signed and notarized by Apple. See [macOS package](#macos-package-pkg). |
| any | [SHA256SUMS.txt](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/SHA256SUMS.txt) | Check your download before you install it. |

Check the checksum with `sha256sum -c SHA256SUMS.txt --ignore-missing` (Linux),
`shasum -a 256 -c SHA256SUMS.txt --ignore-missing` (macOS), or compare the
output of `Get-FileHash .\TownCompute-Setup-0.2.0.exe` with the matching line
(Windows). The [release notes](../releases/v0.2.0.md) and the
[CHANGELOG](../../CHANGELOG.md) list what is in 0.2.0 and its known limits.

The installers are built by `deploy\windows\build.ps1`,
`deploy/linux/build-deb.sh` and `deploy/macos/build-pkg.sh`. Everything below
also works as a developer setup without an installer.

## Prerequisites

| Part | Version used | Notes |
| --- | --- | --- |
| Rust | stable | Builds the service (router, auth, HTTPS). |
| Node.js | 22 | Builds the dashboard. |
| pnpm | 10 | Dashboard package manager. |
| Postgres | 18.6 in the dev setup; 17.6 in the Windows installer; the distribution's package on Linux | Stores all service data. |
| LUCID | separate project | Installed or built as-is; AGPL-3.0-or-later. |
| SearXNG | pinned commit `4101794`, with its own CPython 3.12 | Web search. The installers bundle it; a developer setup can point at any SearXNG. |

The service includes its own chat router and member sign-in; no external AI
gateway is needed.

You also need a base64-encoded 32-byte encryption key. Generate one without
printing it into shell history if you can:

```sh
openssl rand -base64 32
```

## Ports

| Service | Address |
| --- | --- |
| Postgres | `127.0.0.1:5544` |
| LUCID (Desktop app / lucidd) | `127.0.0.1:11435` |
| LUCID peer-to-peer listener | `0.0.0.0:4002` (TCP; open it between a hub and its helpers) |
| Web search (bundled SearXNG, hub only) | `127.0.0.1:18888` by default; loopback only, never opened to the network |
| TownCompute service | `127.0.0.1:8090` in the dev setup; code default `127.0.0.1:8080` |
| TownCompute over HTTPS | the port saved in the setup wizard, by default 443; the service listens on `BIND_ADDR`'s address and port otherwise |
| Dashboard dev server | `127.0.0.1:5173` |

The installers use their own Postgres port: the Windows installer's
`TownComputePostgres` listens on `127.0.0.1:5545`, and the Linux package uses
the distribution's PostgreSQL on 5432.

In the dev setup everything binds to localhost by default. The installers make the
service listen on `0.0.0.0:8090` by default; see
[Settings that updates keep](#settings-that-updates-keep) for another address. To reach members on the network in a dev setup, set
`BIND_ADDR` and the TLS variables below.

### If a port is already in use

The installers do not assume the ports above are free. Before configuring, each
one checks `127.0.0.1` and `0.0.0.0` for anything else already listening, and
leaves a re-install's own running TownCompute processes alone. When another
program holds a port, the installer takes the first free port in the range and
writes it to `hub.env`, so the service, LUCID, the join and status commands and
the firewall rule all use the same port: LUCID's API moves from 11435 up through
11455, its peer-to-peer port from 4002 through 4022, the dashboard from 8090
through 8110 (Windows embedded Postgres moves from 5545 through 5565). The
installer log and `hubctl status` / `towncompute-status` print the ports it
chose, and the Start-menu dashboard shortcut opens the chosen one. A re-install
keeps the ports already saved in `hub.env` when they are free. If HTTPS (443) is
busy at install time the install still succeeds; the setup wizard then needs a
different HTTPS port. Only when every port in a range is taken does the
installer stop, naming the program that holds the port.

## Configuration

Configuration lives in `.env` files. They are gitignored. Never commit them, and
never paste real values into a document, ticket or chat.

### TownCompute service

| Variable | Required | Meaning |
| --- | --- | --- |
| `DATABASE_URL` | yes | Postgres connection string for the service. |
| `TOWNCOMPUTE_KEY_ENC_KEY` | yes | Base64 32-byte AES key for encrypting stored provider keys. |
| `BIND_ADDR` | no | Listen address; default `127.0.0.1:8080` (the installers write `0.0.0.0:8090`). |
| `TOWNCOMPUTE_DEFAULT_MODEL` | no | Local model name; default `phi4-mini:latest`. |
| `TOWNCOMPUTE_LUCID_URL` | no | Local engine base URL; default `http://127.0.0.1:11435/v1`. Also editable per organization in the dashboard. |
| `TOWNCOMPUTE_TRUSTED_PROXIES` | behind a reverse proxy | Comma-separated IP addresses of proxies whose headers are believed. Such a proxy must send `X-Forwarded-For`; if it also sends `X-Real-IP`, both must name the same visitor. Empty (the default) ignores the headers. |
| `TOWNCOMPUTE_COOKIE_SECURE` | no | Set to `1` to force `Secure` cookies; it is automatic when TLS is configured. |
| `TOWNCOMPUTE_LOCAL_ONLY` | no | Set to `1` to pin local-only mode on. |
| `TOWNCOMPUTE_SEARCH_URL` | no | Base URL of a SearXNG server, for example `http://127.0.0.1:18888`. Empty or unset turns web search off. The hub installers set it; on an installed hub, keep the line and leave its value empty (a deleted line gets the bundled address at the next update). |
| `TOWNCOMPUTE_SEARCH_PLAN_MODEL` | no | Model that plans each web search. Empty or unset uses the member's own model. See [Make web search lighter](#make-web-search-lighter). |
| `TOWNCOMPUTE_DASHBOARD_DIR` | no | Serve the built dashboard from this directory. |
| `TOWNCOMPUTE_DATA_DIR` | no | Where generated files live, including a test certificate. Default `./data`. |
| `TLS_CERT_PATH`, `TLS_KEY_PATH` | no | Serve HTTPS. Without them the service listens on plain HTTP. These two win over the saved wizard settings. |
| `TOWNCOMPUTE_TLS_DIRS` | no | Comma or semicolon list of folders the HTTPS wizard may read certificate files from. Default: `TOWNCOMPUTE_DATA_DIR`. |
| `TOWNCOMPUTE_PG_BIN_DIR` | for backups | Folder holding `pg_dump` and `pg_restore`. Without it the service looks on `PATH`. |
| `TOWNCOMPUTE_LUCID_CONTROL_TOKEN_FILE` | for staff machine pages | File holding LUCID's control token; used by Your computers and System status. |
| `TOWNCOMPUTE_NEW_STAFF_PASSWORD` | for `create-staff` | Password for the CLI helper; read from the environment. |

The service applies `service/migrations/` at startup.

### Settings that updates keep

Each update or re-run of the installer on a hub writes `hub.env` again. It keeps
`TOWNCOMPUTE_TRUSTED_PROXIES`, `TOWNCOMPUTE_TLS_DIRS`, `TLS_CERT_PATH`,
`TLS_KEY_PATH`, `TOWNCOMPUTE_DEFAULT_MODEL`, `TOWNCOMPUTE_LOCAL_ONLY`,
`TOWNCOMPUTE_SEARCH_PLAN_MODEL`, `TOWNCOMPUTE_RELEASES_URL` and
`TOWNCOMPUTE_COOKIE_SECURE=1`. An empty `TOWNCOMPUTE_SEARCH_URL` stays empty, and
the address of another search server stays. The address in `BIND_ADDR` stays too,
when it is an IPv4 address or an IPv6 address in square brackets; anything else,
such as `localhost`, becomes `127.0.0.1`. A hub that listens only on a loopback
address gets no dashboard firewall rules, and a configure run removes the ones
TownCompute noted as its own; on Linux a rule for 443 that an earlier version
made can stay, so remove it yourself. Do not put a comment after a value: Windows
and Linux read it as part of the value.

Some values stop the run; change the line and run it again:

- **Windows:** a kept value with a letter outside plain ASCII (an accented letter
  in a path, for example). Write it with plain letters and run the installer.
- **Linux:** a value with an open quote, or one that ends with a backslash. Put it
  on one line and run `towncompute-configure`. Nothing is changed.
- **macOS:** a value that cannot be read safely, such as one with an open quote,
  `$VAR`, a leading `~` or a command. Put it in single quotes on one line and run
  `towncompute-configure`. Nothing is changed.

Going back to 0.1.15 on Windows (**Go back to version X**) runs that version's
setup script, which writes `hub.env` without these settings, except
`TOWNCOMPUTE_SEARCH_PLAN_MODEL`: add them again afterwards. Web search is on
again and the hub listens on its default address. If `TOWNCOMPUTE_LOCAL_ONLY=1`
stood in `hub.env`, turn on **Local-only mode** on
**Monthly allowance** at once.

**TLS settings precedence.** On start the service uses `TLS_CERT_PATH` and
`TLS_KEY_PATH` when both are set in the environment. Otherwise it reads
`org_settings.tls_mode`, `tls_cert_path` and `tls_key_path`, saved by the setup
wizard. `cert` means the two saved PEM paths; `self_signed` means
`<TOWNCOMPUTE_DATA_DIR>/tls/self-signed-cert.pem` and
`self-signed-key.pem`, made by the wizard for testing; `acme` means a Let's
Encrypt certificate kept under `<TOWNCOMPUTE_DATA_DIR>/acme/<staging|production>/`;
`none` or empty means plain HTTP. There is no hot reload of the saved settings:
a change takes effect at the next start, and the dashboard says a restart is
needed. A new certificate from an automatic order is swapped in
without a restart. Cookies become `Secure` whenever TLS is in use, including a
certificate saved by the wizard.

**Where the wizard may read a certificate.** When you choose "I already have a
certificate" in the HTTPS step, the files must be inside an allowed folder. With
`TOWNCOMPUTE_TLS_DIRS` unset, the only allowed folder is
`<TOWNCOMPUTE_DATA_DIR>`; set `TOWNCOMPUTE_TLS_DIRS` to a comma or semicolon
list of folders to allow others (for example
`TOWNCOMPUTE_TLS_DIRS=/etc/ssl/private;C:\certs`). A path outside the list, a
relative path, or a file that cannot be opened all get the same plain 400
response, so the form does not reveal which files exist. This setting only
narrows what the setup wizard will read; it does not affect `TLS_CERT_PATH` and
`TLS_KEY_PATH`, which the operator sets directly.

**Automatic certificates.** In the setup wizard's HTTPS step, or Settings >
HTTPS, choose "Automatic certificate (Let's Encrypt)". Enter the public web
address (for example `hub.example.org`, which must point to this computer) and
a contact email. Choose how TownCompute proves the address is yours:

- **DNS record at Hostinger** (the default, called dns-01). Make an API token in
  Hostinger hPanel and paste it into the token field. Hostinger cannot limit a
  token to DNS: the hPanel form has only a name and an expiry date, so a token
  can change everything in your Hostinger account. Give it an expiry date, keep
  it secret, and delete it in Hostinger when you stop using automatic
  certificates. TownCompute stores it encrypted with the service key and never
  shows it again. The DNS zone is filled in from the address and is usually the
  domain without the first part (`hub.example.org` uses `example.org`). This
  works on a private network with no open port.
- **Open port 80** (http-01). TownCompute answers Let's Encrypt on port 80, so
  the network must allow port 80 from the internet.

Leave "Use the Let's Encrypt test server" on for the first try: the test
certificates are not trusted by browsers, but they do not count against the
real limits. Test certificates can also be shorter than the usual 90 days (one
test order got 64 days), so do not read a short lifetime as a fault. Press
"Get certificate now", check the result in plain words, then
turn the test server off and get a real certificate. TownCompute renews it
automatically before it expires. Cloudflare is not supported yet.

For a local HTTPS check, `cargo run --example r1_live -- gen-cert` writes a
self-signed certificate for `localhost`, `127.0.0.1` and a fixed list of local
host names to the folder named in `service/examples/r1_live.rs`. Point
`TLS_CERT_PATH` / `TLS_KEY_PATH` at it and
trust `cert.pem` from the client.

### Command-line helpers

| Variable | Meaning |
| --- | --- |
| `TOWNCOMPUTE_NEW_STAFF_PASSWORD` | Password for `create-staff`; read from the environment, never argv. |
| `restore --file <dump> --into <new_db>` | Restore a backup into a new database. Refuses an existing name. |

## Which engine runs: CUDA, Vulkan or Metal

LUCID runs models with a bundled llama.cpp engine. Each installer picks the
engine for the computer it is on and writes the choice into LUCID's settings.

| System | Engines shipped | How one is chosen |
| --- | --- | --- |
| Windows | Vulkan (`lucid\runtime\`) and CUDA (`lucid\runtime-cuda\`) | CUDA only when both checks below pass; otherwise Vulkan. |
| Linux | CPU (`runtime-cpu/`) and Vulkan (`runtime-vulkan/`) | Vulkan when the Vulkan loader is installed and a real GPU shows up; otherwise CPU. Linux has no CUDA build. |
| macOS (Apple Silicon) | Metal (`runtime/`) | Always Metal. |

On Windows, `scripts\select-llama-runtime.ps1` runs on every install and
every configure run, so a driver update can turn CUDA on or
off. A restart alone does not switch the engine: after a driver update, run the
installer again (or `configure.ps1`), and the engine changes then. CUDA is used
only if:

1. the NVIDIA driver supports CUDA **13.5 or newer**. The script reads the
   `CUDA Version` line (or `CUDA UMD Version` on newer drivers) from the
   header of `nvidia-smi`, with a 20-second limit. A new driver on an old card
   is not enough on its own; and
2. the CUDA `llama-server --list-devices` exits with 0 within 20 seconds and
   lists a CUDA device.

If either check fails, or `nvidia-smi` is missing, TownCompute uses Vulkan and
the install log says why (for example "driver supports CUDA 13.2, build needs
13.5"). Nothing needs to be set by hand.

## Check the computer before installing

Every installer looks at the computer before it configures anything. This is
advice only: a small computer still installs and still works, just with fewer
models or slower answers.

The check reads:

- total memory,
- free disk space on the drive that holds the data folder,
- the operating system version, and
- the graphics devices the bundled `llama-server --list-devices` reports
  (Vulkan on Windows and Linux, Metal on macOS; a Windows hub whose NVIDIA
  driver also supports the bundled CUDA build reports its CUDA device). CPU
  math-library backends (`BLAS`, `CPU`) and devices that report 0 MiB are not
  counted as graphics cards.

It prints plain advice, for example:

- "8 GB of memory or less: only small AI models will run well."
- "Graphics card found: AMD Radeon 8060S (24.0 GB)." or, when llama.cpp sees
  no device, "No graphics card found: answers will be slow."
- "Less than 20 GB free disk: there is no room for most models."
- "This computer fits: IBM Granite 4.2 3B (2.1 GB)." (the sizes come from
  `deploy/models.lock`)

It also suggests a role, **Good main hub** or **Good helper**. The same facts
are saved for the dashboard as `hardware-check.json` in the data folder:

| System | Data folder |
| --- | --- |
| Windows | `%ProgramData%\TownCompute\data` |
| Linux | `/var/lib/towncompute/data` |
| macOS | `/Library/Application Support/TownCompute/data` |

The Windows installer shows the lines on its last page. A silent install puts
them in the configure log (`%ProgramData%\TownCompute-configure.log`) instead.
The dashboard shows the hub's check on **Your computers**, under **This
computer**, as **Installer hardware check**.

Run the check by hand again (it only reads; on Windows, as administrator):

```powershell
powershell -ExecutionPolicy Bypass -File "C:\Program Files\TownCompute\scripts\hardware-check.ps1" `
  -DataDir "$env:ProgramData\TownCompute\data" `
  -ModelsLock "C:\Program Files\TownCompute\scripts\models.lock" `
  -LlamaServer "C:\Program Files\TownCompute\lucid\runtime\llama-server.exe"
```

```sh
# Linux
sudo /opt/towncompute/bin/hardware-check \
  --data-dir /var/lib/towncompute/data \
  --models-lock /opt/towncompute/bin/models.lock \
  --llama-server /opt/towncompute/lucid/runtime-cpu/llama-server
# macOS: same flags, with /usr/local/towncompute/bin and /Library/Application Support paths
```

## Architecture

A short overview. The full diagrams (request flows, web search, the data model,
the engine choice) are in [the architecture document](../architecture.md).

```mermaid
flowchart LR
    Browser["Browser<br/>dashboard and chat page"]
    Service["TownCompute service<br/>Rust, axum, router"]
    DB[("Postgres")]
    Plan["Plan step<br/>NO_SEARCH or SEARCH"]
    Searx["SearXNG<br/>127.0.0.1 only"]
    Web["Public search engines<br/>and web pages"]
    Lucid["LUCID on the hub<br/>llama.cpp engine"]
    Helpers["Helper computers<br/>LUCID peers"]
    Backup["Backup providers"]

    Browser -->|"HTTPS or HTTP"| Service
    Service --> DB
    Service --> Plan
    Plan -->|"phrases"| Searx
    Searx --> Web
    Service -->|"pages, SSRF guard"| Web
    Service -->|"local first"| Lucid
    Lucid <-->|"TCP 4002"| Helpers
    Service -.->|"fallback"| Backup
```

One Rust service holds identity, allowances, the router and the web search
code. LUCID is a separate program on the same computer. Helpers join the hub's
LUCID circle and add model capacity. SearXNG runs on the hub only.

## Two ways to install: main hub or helper

Every installer can set up a computer in one of two modes.

- **Main hub** is the computer people open. It keeps the PostgreSQL database,
  the TownCompute service and dashboard, and LUCID with its llama.cpp engine.
- **Helper** only adds AI power to a hub. It runs LUCID and its supervisor and
  nothing else: no PostgreSQL, no TownCompute service, no dashboard firewall
  rule. A helper still uses the same pinned LUCID and llama.cpp release as the
  hub.

A helper joins the hub with one code made on the hub's **Your computers** page
(**Invite a computer**). The code looks like `tcjoin1.<base64url JSON>` and
carries the LUCID invitation, one bootstrap address per LAN address of the hub,
the hub's dashboard URL and a single-use back token. It lasts 15 minutes by
default. The join command saves the addresses to `LUCIDD_BOOTSTRAP_PEERS` in
`hub.env`, restarts LUCID with one `--bootstrap-peer` per address, enrolls,
waits up to 120 s for approval (re-sending once if a restart drops it back to
idle). The hub's invitation offers trust in both directions and the helper
accepts it, so the hub can use the helper's models, also those it gets later. The
helper then calls `POST /helper/enroll-back` once to close the code.
With a hub before 0.2.0 the helper instead makes its own invitation and calls the
hub's `POST /helper/enroll-back`; LUCID makes that invitation only after it has
loaded a model. Finally it calls `/api/lucid/provide` for every local model (on
Windows only for those that fit). LUCID ends a join after 30 days; then join again with a new code. Both computers need
LUCID's peer-to-peer port (TCP 4002) open on the local network. A hub whose
`BIND_ADDR` is a loopback address makes no join code.

With HTTPS, the code also carries the print of the certificate the hub serves
(`hub_pin` and `hub_cert`), and the helper checks it before it sends the back
token to `/helper/enroll-back`. A code without them has the certificate checked by the
system. If the join command says "Joined, but the hub's certificate is not the
one in this join code, so nothing was sent to it. Make a new code on the hub and
join again.", make a new code and run the join command with it. With automatic
HTTPS, a code made before the real certificate has arrived names the temporary
one. When the join runs without a terminal, the message is in a log: Windows
installer `%ProgramData%\TownCompute-hubctl.log`; Windows setup page
`%ProgramData%\TownCompute\logs\role-switch.log`; Linux setup page
`/var/log/towncompute-role.log`; macOS setup page
`/Library/Logs/TownCompute/role.log`.

One join runs at a time. On Linux and macOS, a second one stops with "another
join is running on this computer" and names the lock folder
(`/run/towncompute-join.lock`; macOS `/var/run/towncompute-join.lock`). Remove
that folder only if no join is running. Windows leaves nothing on disk.

On Windows the installer puts the Visual C++ runtime beside
`towncompute-service.exe`, so a helper on a new PC can run its update task.

In both modes LUCID's HTTP control API stays on `127.0.0.1`; only its
peer-to-peer listener is on the LAN (`/ip4/0.0.0.0/tcp/4002`). Each installer
writes LUCID's `node.toml` with the shipped `llama-server` path and SHA-256 and
passes it with `--node-config`. An upgrade changes only those two runtime
values and keeps every other setting already in the file (`model_dirs`,
approved model lists, `peer_labels`, cluster settings, `[[model_profiles]]`). That is what makes `GET /api/lucid/runtime`
report the engine as `ready`; the `--llama-server-binary` flag alone does not.

Commands for hubs and helpers:

| Computer | Status | Join a hub | Models on a helper |
| --- | --- | --- | --- |
| Windows | `hubctl.ps1 status` | `hubctl.ps1 join <tcjoin1...>` | `hubctl.ps1 get-model [name]`, `hubctl.ps1 models`, `hubctl.ps1 offer` |
| Linux | `sudo towncompute-status` | `sudo towncompute-join <tcjoin1...>` | `sudo towncompute-get-model [name]`, `sudo towncompute-models`, `sudo towncompute-offer` |
| macOS | `sudo towncompute-status` | `sudo towncompute-join <tcjoin1...>` | `sudo towncompute-get-model [name]`, `sudo towncompute-models`, `sudo towncompute-offer` |

The status command prints the mode, whether LUCID is running, the engine state
from LUCID's runtime endpoint, and the circle peer count. `get-model` downloads
the list's default model (or the named one) from `deploy/models.lock` into
LUCID's model folder, checks its size and SHA-256, imports it with LUCID's
`POST /api/pull` and offers it; a failed download leaves no half file.
`models` lists local models and whether each is offered; `offer` offers them
all again. A helper also offers its models whenever LUCID starts
(`ExecStartPost` on Linux, the launchd wrapper on macOS, the supervisor on
Windows), unless `TOWNCOMPUTE_OFFER_MODELS=0` is set in `hub.env` or the
computer has not joined a hub.

## Windows installer

`deploy\windows\build.ps1` builds one `.exe` that installs the whole hub on a
Windows computer. The release file, `TownCompute-Setup-0.2.0.exe`, is signed by
Scott Converse (Authenticode); download it from the
[release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0).
It installs PostgreSQL, the TownCompute service with the built dashboard,
and LUCID with its llama.cpp runtime. No Python, Node or Prisma is
installed for you to manage; the web search server brings its own private
Python inside the install folder. No AI model is bundled; the setup wizard downloads a pinned starter
model (`deploy/models.lock`: GGUF file URL, size and SHA-256) into the model
folder and asks LUCID to import it, so a new hub with no group peers still
gets a working model.

The installer asks **How will this computer be used?** with **Main hub** and
**Helper** as the two choices. When **Helper** is picked on a computer that is
not already a helper, a **Join a hub** page asks for the join code (it checks
`tcjoin1.` followed by base64url characters, at most 4096 characters) and passes
it to `configure.ps1 -Join`. An upgrade of a helper keeps its role and asks for
nothing. For a silent install pass the mode and, for a
helper, the join code:

```
TownCompute-Setup-0.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /MODE=helper /JOIN="tcjoin1...."
```

A fresh install defaults to hub; a repair install without `/MODE` keeps the
mode already installed. A helper install does
not create the Postgres cluster, does not register the `TownComputePostgres`
service, does not start the TownCompute service, and removes the dashboard
firewall rule. The join code is kept in `config\join.code` and sent once LUCID
is listening, so `/JOIN` works in a silent install.

Build it on a machine that already has the inputs (the cached PostgreSQL zip,
Rust, pnpm and Inno Setup):

```powershell
powershell -ExecutionPolicy Bypass -File deploy\windows\build.ps1
```

LUCID and llama.cpp are not built locally. `build.ps1` reads
`deploy\third-party.lock` and downloads the Windows archive from the pinned
`https://github.com/forkcommons/towncompute-third-party` release (tag
`deps-d0f55b8-llama-b13526`: LUCID commit `d0f55b8`, llama.cpp release
`b13526`). The archive is cached in `C:\dev\tc-build\cache` and its SHA-256 is
checked against the lock before it is used.

A local build writes `C:\dev\tc-build\win3\out\TownCompute-Setup-<version>-unsigned.exe`
and `SHA256SUMS`. The build does not sign; the release process signs the final
installer (as `TownCompute-Setup-<version>.exe`) before publishing.

### What is installed where

| Path | Contents |
| --- | --- |
| `C:\Program Files\TownCompute\service\towncompute-service.exe` | The Rust service. |
| `C:\Program Files\TownCompute\dashboard\` | The built dashboard (the service serves it). |
| `C:\Program Files\TownCompute\lucid\lucidd.exe` | LUCID. |
| `C:\Program Files\TownCompute\lucid\runtime\` | The Vulkan llama.cpp runtime (`llama-server` and DLLs). |
| `C:\Program Files\TownCompute\lucid\runtime-cuda\` | The CUDA llama.cpp runtime (official CUDA 13.5 build). It is used only when the engine check passes; see [Which engine runs](#which-engine-runs-cuda-vulkan-or-metal). |
| `C:\Program Files\TownCompute\searxng\` | Hub only: the bundled web search server (`python\`, `src\`, `site\` and the settings template). |
| `C:\Program Files\TownCompute\postgres\` | PostgreSQL 17.6 binaries and tools. |
| `C:\Program Files\TownCompute\scripts\` | `configure.ps1`, `hub-host.ps1`, `hubctl.ps1`, `uninstall.ps1`. |
| `C:\Program Files\TownCompute\licenses\` | `LICENSE`, `NOTICE` and third-party license texts. |

Data and configuration live outside the program folder so an uninstall can keep
them:

| Path | Contents |
| --- | --- |
| `%ProgramData%\TownCompute\pgdata\` | The PostgreSQL cluster. |
| `%ProgramData%\TownCompute\data\` | `TOWNCOMPUTE_DATA_DIR`: generated files, including a test certificate. |
| `%ProgramData%\TownCompute\lucid\` | LUCID identity key and its `.control-token` sidecar. |
| `%ProgramData%\TownCompute\models\` | Models downloaded by the wizard; `TOWNCOMPUTE_MODEL_DIR` names this folder to the service. |
| `%ProgramData%\TownCompute\backups\` | Default place for database backups. |
| `%ProgramData%\TownCompute\logs\` | Service, LUCID and web search logs, plus `update-prep.log`. |
| `%ProgramData%\TownCompute\searxng\settings.yml` | Hub only: web search settings with a generated secret. |
| `%ProgramData%\TownCompute\run\` | Process id files kept by the supervisor. |
| `%ProgramData%\TownCompute\config\hub.env` | Secrets and settings; readable only by SYSTEM, Administrators and the installing user. |

Only SYSTEM and Administrators can read or change `%ProgramData%\TownCompute`.
Two folders in it have more: `pgdata` is also open to the Postgres service
account, and `pgdata` and `config` to the installing user. The installer sets
these rights on every install and update:

- Files of other accounts become the property of Administrators and stay where
  they are. In `data\updates`, `data\setup` and `run`, which only TownCompute
  fills, they are deleted. In `lucid` and `searxng`, and for a `pgdata` folder
  of another account, they are moved to `set-aside`. Links made by other accounts are removed; what they
  point at is not touched.
- If another account made the folder before the first install, the installer
  renames it to `TownCompute.set-aside-<date>` and starts with a new folder.
- The configure log (`%ProgramData%\TownCompute-configure.log`) says what was
  corrected.

To look at a file there, for example a log, open your editor or PowerShell as
administrator. If you keep the data or the models on another drive with a link,
set the rights of a linked `models` folder there yourself; the installer only
follows a link of the whole `TownCompute` folder.

### Services, task and ports

The installer registers PostgreSQL as the Windows service `TownComputePostgres`
(127.0.0.1:5545), adds the boot task `TownComputeHub` that runs the supervisor
`hub-host.ps1` as SYSTEM, and adds four inbound firewall rules.
**TownCompute service** (TCP 8090 and 443, and your own HTTPS port if you chose
one) and **TownCompute LUCID** (TCP 4002, LUCID's peer-to-peer port) apply to
Private and Domain networks. **TownCompute service (public network)** and
**TownCompute LUCID (public network)** open the same ports on networks Windows
marks Public, only to computers on the same local network and only to
TownCompute's own programs. A hub that listens only on a loopback address gets no
dashboard rules. If setup fails, the installer says TownCompute is not ready,
names the log file and exits with code 9. A setup file that is damaged or was
changed says so and installs nothing. The supervisor
starts and restarts LUCID (127.0.0.1:11435), the service (`0.0.0.0:8090`, or
the wizard's saved port when HTTPS is on) and the bundled web search server
(`127.0.0.1:18888`, loopback only), with backoff. On a helper the same
boot task supervises only LUCID; there is no Postgres service, no TownCompute
service and no dashboard firewall rules.

Re-running `configure.ps1` with `-Mode helper` or `-Mode hub` converts an
existing install. Converting to a helper stops and unregisters the Postgres
service and stops the hub supervisor's service child; the database files stay
on disk, so `-Mode hub` can bring the same hub back.

After a silent install, open `http://localhost:8090/setup`; an interactive
install opens it for you. The wizard's HTTPS step can add TLS later; the service
reads the saved certificate on its next start. The **TownCompute dashboard**
Start Menu shortcut and the installer's final link run
`scripts\open-dashboard.cmd`, which asks `hubctl.ps1` where the service answers:
`http://localhost:8090/` before HTTPS, then `https://localhost:<saved port>/`,
with `/setup` appended while setup is not complete.

### Start, stop and status

Use PowerShell opened with **Run as administrator**. This also holds for
`models`, `get-model` and `offer`.

```powershell
powershell -File "C:\Program Files\TownCompute\scripts\hubctl.ps1" status
powershell -File "C:\Program Files\TownCompute\scripts\hubctl.ps1" stop
powershell -File "C:\Program Files\TownCompute\scripts\hubctl.ps1" start
powershell -File "C:\Program Files\TownCompute\scripts\hubctl.ps1" join "tcjoin1...."
```

`status` prints the mode, LUCID, the engine state from
`/api/lucid/runtime`, the circle peer count, and on a hub the dashboard,
Postgres and task state. `stop` stops the supervisor, LUCID, the service and
the Postgres service; data stays on disk. `start` wakes the boot task and waits
for the service port on a hub (the wizard's saved port when HTTPS is on,
otherwise 8090) or for LUCID on a helper. `join` prints
`Joined the hub. This computer now offers: <models>` or a plain
`Could not join: ...`. The Start Menu has
start and stop shortcuts and, on a hub only, a dashboard link that follows the
current scheme and port.

### Uninstall

Use **Settings → Apps → TownCompute → Uninstall** (or
`C:\Program Files\TownCompute\unins000.exe`). The uninstaller asks whether to
remove the hub database, configuration and logs; answer No to keep them for a
reinstall. Silent runs: `/VERYSILENT /SUPPRESSMSGBOXES` keeps data,
`/VERYSILENT /SUPPRESSMSGBOXES /REMOVEDATA=1` removes it. Uninstall stops the hub,
removes the boot task, the Postgres service, the firewall rules, the Start Menu
group, the Add/Remove Programs entry and the program folder.

## Linux package (.deb)

`deploy/linux/build-deb.sh` builds one `.deb` for Ubuntu 24.04 and Debian 12
from parts that are already built. The release file is
`towncompute_0.2.0_amd64.deb` on the
[release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0);
it is built and tested in CI. It
packages the TownCompute service, the dashboard, and the pinned `lucidd` and
llama.cpp `llama-server` runtime from
`https://github.com/forkcommons/towncompute-third-party` (release
`deps-d0f55b8-llama-b13526`: LUCID commit `d0f55b8`, llama.cpp release
`b13526`). The archive's SHA-256 is checked against `deploy/third-party.lock`.
The package uses the distribution's PostgreSQL instead of bundling one.

```sh
deploy/linux/build-deb.sh \
  --service build/towncompute-service \
  --dashboard build/dashboard \
  --lucidd build/lucidd \
  --llama-runtime build/llama-runtime \
  --out build/linux
```

The output is `build/linux/towncompute_<version>_amd64.deb` and `SHA256SUMS`.
The version comes from `service/Cargo.toml`. The full build and test run happens
in GitHub Actions, `.github/workflows/linux-package.yml`: built on Ubuntu 22.04,
so that it also starts on Debian 12, and tested on Ubuntu 24.04; the pinned LUCID commit and llama.cpp build are in
`deploy/third-party.lock` and `deploy/linux/README.md`.

### Install

```sh
sudo apt-get install -y ./towncompute_0.2.0_amd64.deb
```

`Recommends:` installs `postgresql` and `postgresql-client`, and a default
`apt install` pulls recommended packages in, so a hub is unchanged. To install
a helper, ask for it at install time and skip the recommended PostgreSQL
packages:

```sh
sudo TOWNCOMPUTE_INSTALL_MODE=helper apt-get install -y --no-install-recommends \
  ./towncompute_0.2.0_amd64.deb
```

You can also choose the role after a plain install, in the browser. A fresh
hub with no staff account shows two choices on its first setup page: **Start a
new hub here** or **Make this computer a helper for an existing hub** (with a
join code box). The service checks the code (`join_code.rs` decoder plus a
strict charset, prefix and 4096-character limit), refuses the request unless
`needs_setup` is true and the visitor is on this computer or the local network,
and writes `<data>/setup/role-request.json` (mode 0600, only the code). A root
trigger picks it up: `towncompute-role.path` starts `towncompute-role.service`
(macOS: LaunchDaemon `org.towncompute.role`, WatchPaths), which runs
`towncompute-apply-role`. That script deletes the request first, checks the code
again, refuses a computer that is already a helper, then runs
`towncompute-configure --mode helper` and `towncompute-join`. It writes
`/run/towncompute-role/role-result.json` (macOS `/var/run/towncompute-role`);
the page polls it. Becoming a helper stops the hub service, so the page can lose
contact when the change worked; it then says so and asks you to check **Your
computers** on the main hub. On Windows
the service starts a one-shot SYSTEM task, `TownComputeRoleSwitch`, that runs
`scripts\role-switch.ps1` (stop, `configure.ps1 -Mode helper -Join`, start); the
result is `data\setup\role-result.json`. Log: `/var/log/towncompute-role.log`,
`/Library/Logs/TownCompute/role.log`, or `logs\role-switch.log`.

With the package option above, the post-install script runs
`towncompute-configure --mode helper` and
starts only `towncompute-lucid.service`; no PostgreSQL role, database or hub
service is created. An existing `hub.env` keeps its mode, so an upgrade never
changes the role. If a hub ends up without PostgreSQL,
`towncompute-configure` stops with a clear message saying to install it. The
post-install script creates the system user `towncompute` and its data
directory; for a hub it also creates the PostgreSQL role and database
`towncompute` with `runuser -u postgres psql`, writes
`/etc/towncompute/hub.env` (mode 600, owner root:towncompute) with the generated
encryption key and database password, enables `towncompute-lucid.service` and
`towncompute.service`, starts them, and prints:

```
TownCompute configured. Open http://<this computer>:8090/setup
```

The wizard's HTTPS step can add TLS later; the service reads the saved
certificate on its next start. No AI model is bundled; the wizard downloads one
through LUCID.

A package install is a main hub unless `TOWNCOMPUTE_INSTALL_MODE=helper` is set
as above. Advanced: convert an installed hub to a helper from a terminal, optionally
joining a hub in the same command (the first setup page does this for you):

```sh
sudo /opt/towncompute/bin/towncompute-configure --mode helper --join 'tcjoin1....'
```

The conversion stops and disables `towncompute.service` and the distribution's
PostgreSQL, keeps only `towncompute-lucid.service`, and rewrites
`/etc/towncompute/hub.env` with `TOWNCOMPUTE_MODE=helper`. The hub's data and
database files stay on disk. `--mode hub` converts it back: PostgreSQL and the
TownCompute service are enabled and started again. On a hub the configure
script also opens TCP 4002 in `ufw` or `firewalld` when one of them is active;
a helper opens the same port and nothing else. It also opens the dashboard port,
443 and a saved HTTPS port. After you save a new HTTPS port in the dashboard, run
`sudo towncompute-configure` to open it.

### What is installed where

| Path | Contents |
| --- | --- |
| `/opt/towncompute/service/towncompute-service` | The Rust service. |
| `/opt/towncompute/dashboard/` | The built dashboard (the service serves it). |
| `/opt/towncompute/lucid/lucidd` | LUCID. |
| `/opt/towncompute/lucid/runtime-cpu/` | The CPU `llama-server` and its shared libraries. |
| `/opt/towncompute/lucid/runtime-vulkan/` | The Vulkan `llama-server` and its shared libraries. |
| `/opt/towncompute/searxng/` | Hub only: the bundled web search server (own CPython, source, locked wheels). |
| `/opt/towncompute/bin/towncompute-configure` | Creates the database, role and `hub.env`; re-runnable; `--mode helper` converts this computer. |
| `/opt/towncompute/bin/towncompute-join` | Sends a join code to this computer's LUCID. |
| `/opt/towncompute/bin/towncompute-status` | Prints mode, LUCID, engine and circle state. |
| `/opt/towncompute/bin/towncompute-get-model` | Downloads, checks, imports and offers a model from `models.lock`. |
| `/opt/towncompute/bin/towncompute-models` | Lists local models and whether they are offered. |
| `/opt/towncompute/bin/towncompute-offer` | Offers every local model; `--auto` is the start-time call. |
| `/opt/towncompute/bin/towncompute-model-lib` | Shared helpers for those three commands. |
| `/opt/towncompute/bin/models.lock` | The starter-model list (URL, size, SHA-256). |
| `/opt/towncompute/licenses/` | `LICENSE`, `NOTICE` and third-party license texts. |
| `/lib/systemd/system/towncompute.service` | The hub service unit. |
| `/lib/systemd/system/towncompute-lucid.service` | The LUCID unit. |
| `/lib/systemd/system/towncompute-searxng.service` | The web search unit (hub only). |

| Path | Contents |
| --- | --- |
| `/var/lib/towncompute/data/` | `TOWNCOMPUTE_DATA_DIR`: generated files, including a test certificate. |
| `/var/lib/towncompute/lucid/` | LUCID identity key and its `.control-token` file. |
| `/var/lib/towncompute/models/` | Models downloaded by the wizard. |
| `/var/lib/towncompute/backups/` | Default place for database backups. |
| `/var/lib/towncompute/searxng/settings.yml` | Hub only: web search settings with a generated secret. |
| `/etc/towncompute/hub.env` | Secrets and settings; root:towncompute, mode 600. |

Logs go to journald. All three units run as the unprivileged `towncompute` user with
`NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` and writes limited to
`/var/lib/towncompute`.

### Ports and services

LUCID listens on 127.0.0.1:11435 (with its peer-to-peer listener on
`/ip4/0.0.0.0/tcp/4002` so peers on the local network can reach it), the
service on `0.0.0.0:8090`, the bundled web search server on `127.0.0.1:18888`
and PostgreSQL on the distribution's default 5432. All units restart on failure. The service is ordered after
`postgresql.service` and `towncompute-lucid.service` and requires LUCID;
PostgreSQL is a soft dependency because `postgresql.service` is generated by
the distribution's init script. A helper runs only `towncompute-lucid.service`.
`towncompute-searxng.service` runs on a hub only.

### Start, stop and status

```sh
sudo /opt/towncompute/bin/towncompute-status
sudo /opt/towncompute/bin/towncompute-join 'tcjoin1....'
sudo /opt/towncompute/bin/towncompute-get-model
sudo /opt/towncompute/bin/towncompute-models
sudo /opt/towncompute/bin/towncompute-offer
systemctl status towncompute towncompute-lucid towncompute-searxng postgresql
sudo systemctl restart towncompute
sudo systemctl stop towncompute towncompute-lucid
sudo systemctl start towncompute-lucid towncompute
```

`towncompute-status`, `towncompute-join` and the three model commands need root
because they read LUCID's control token; `get-model` also writes into the
model folder.

### Remove and purge

```sh
sudo apt-get remove towncompute    # keeps data, configuration and database
sudo apt-get purge towncompute     # removes data, configuration, user and database
```

A remove keeps `/var/lib/towncompute`, `/etc/towncompute/hub.env`, the
`towncompute` database and role, so a reinstall resumes with the same
organization and secrets. A purge drops the database and role, deletes the data
and configuration directories, and removes the system user and group.

## macOS package (.pkg)

`deploy/macos/build-pkg.sh` builds one `.pkg` for Apple Silicon Macs from parts
that are already built. It installs the same four things as the Linux package,
run by launchd instead of systemd, and bundles PostgreSQL 17.6 as the Windows
installer does (a private cluster on 127.0.0.1, started by the launchd job
`org.towncompute.postgres`).

The release package, `TownCompute-0.2.0-arm64.pkg`, is Developer ID signed and
notarized by Apple, so Gatekeeper accepts it. The `.pkg` that
`build-pkg.sh` builds from this repository is unsigned and not notarized; it is
the input to a separate public workflow,
[scottconverse-apps/towncompute-macos-signing](https://github.com/scottconverse-apps/towncompute-macos-signing),
which signs every Mach-O binary with an Apple Developer ID, notarizes it with
Apple, staples the ticket and uploads `TownCompute-<version>-arm64-signed.pkg`.
That signed, notarized copy is the Mac package on the release page.

```sh
deploy/macos/build-pkg.sh \
  --service build/towncompute-service \
  --dashboard build/dashboard \
  --lucidd build/lucidd \
  --llama-runtime build/llama-runtime \
  --out build/macos
```

The output is `build/macos/TownCompute-<version>-arm64.pkg`. Program files go
under `/usr/local/towncompute` (not `/Applications`, which is for GUI apps),
data in `/Library/Application Support/TownCompute`, configuration and secrets in
`/usr/local/etc/towncompute/hub.env`, and the launchd jobs in
`/Library/LaunchDaemons/org.towncompute.service.plist` and
`org.towncompute.lucid.plist`; a hub also has `org.towncompute.searxng.plist`
for web search (SearXNG under `/usr/local/towncompute/searxng`).

Nothing else needs to be installed first; the package carries PostgreSQL:

```sh
sudo installer -pkg TownCompute-0.2.0-arm64.pkg -target /
```

The post-install script creates the hidden user `_towncompute`, writes
`hub.env` with a generated password and encryption key (kept on upgrades), loads
the launchd jobs and prints the setup address. On a hub it first creates the
PostgreSQL cluster in `/Library/Application Support/TownCompute/pgdata` (port
5545, or the next free port to 5565; loopback only), starts it, and creates the
`towncompute` role and database. An upgraded hub whose `hub.env` already names
another PostgreSQL server (an earlier Homebrew setup) keeps that server and its
database; if that server is not answering, the package keeps its files and
`towncompute-configure` says to start it and run itself again.

Logs are in `/Library/Logs/TownCompute/` (`service.log`, `lucid.log`, `searxng.log`, `postgres.log`).

To install a helper instead, write the mode before installing (the macOS
installer does not forward the caller's environment):

```sh
printf '%s\n' helper | sudo tee /var/tmp/towncompute-install-mode
sudo installer -pkg TownCompute-0.2.0-arm64.pkg -target /
```

The post-install script then runs `towncompute-configure --mode helper`, loads
only `org.towncompute.lucid`, and needs no PostgreSQL. The marker file is
removed once read, and an existing `hub.env` keeps its mode, so an upgrade never
changes the role.

Convert a Mac to a helper, optionally joining a hub in the same command:

```sh
sudo /usr/local/towncompute/bin/towncompute-configure --mode helper --join 'tcjoin1....'
```

The conversion unloads `org.towncompute.service`, keeps only
`org.towncompute.lucid`, and rewrites `hub.env` with `TOWNCOMPUTE_MODE=helper`.
It does not need PostgreSQL: it stops the bundled PostgreSQL job (the data stays on disk) and leaves any other PostgreSQL server alone. A
macOS helper does not manage a firewall; allow incoming TCP 4002 for `lucidd`
in the macOS firewall or the network firewall in front of it.

```sh
sudo /usr/local/towncompute/bin/towncompute-status
sudo /usr/local/towncompute/bin/towncompute-join 'tcjoin1....'
sudo /usr/local/towncompute/bin/towncompute-get-model
sudo /usr/local/towncompute/bin/towncompute-models
sudo /usr/local/towncompute/bin/towncompute-offer
sudo launchctl print system/org.towncompute.service
sudo launchctl kickstart -k system/org.towncompute.service
sudo /usr/local/towncompute/uninstall.sh           # keeps data and configuration
sudo /usr/local/towncompute/uninstall.sh --purge   # removes everything
```

Unlike the Linux package, macOS has no package-manager remove, so the
uninstaller script does it. A plain uninstall keeps the data, `hub.env`, the
database and the `_towncompute` user; `--purge` removes them too.
`.github/workflows/mac-package.yml` builds the package on an Apple Silicon
runner and runs `deploy/macos/ci-test.sh`, which checks install, setup, restart,
uninstall, reinstall and purge the same way `deploy/linux/ci-test.sh` does.

A fresh install opens the seven-step setup wizard. The HTTPS step accepts your
certificate or makes a test one; **System status** checks each part afterward.

![The setup wizard step 1 of 7](../img/wizard.png)

![System status, with one card per part and the recent alerts list](../img/status.png)

## Setting up each part

### Staying awake and keeping the right time

Each installer keeps the computer in the circle: a sleeping computer drops out,
and a drifting clock breaks the tokens the computers exchange. Every change is
printed to the install log, and the uninstaller puts the original values back.
Only plugged-in (AC) sleep settings change; a laptop keeps its battery sleep
settings.

- **Windows**: `configure.ps1` sets the AC standby and hibernate timeouts to
  never (`powercfg /change standby-timeout-ac 0` and
  `hibernate-timeout-ac 0`), starts the Windows Time service and sets it to
  automatic. It does not change a time server that is already configured.
- **Linux**: `towncompute-configure` masks `sleep.target`, `suspend.target`,
  `hibernate.target` and `hybrid-sleep.target` when systemd provides them, so
  systemd cannot put the machine to sleep, and turns on clock sync with chrony
  when it is installed or `timedatectl set-ntp true` otherwise. It skips both
  cleanly when systemd is not running (a container, for example).
- **macOS**: `towncompute-configure` turns off plugged-in sleep
  (`pmset -c sleep 0`), turns on network time
  (`systemsetup -setusingnetworktime on`), and adds LUCID and the TownCompute
  service to the application firewall with
  `socketfilterfw --add` and `--unblockapp`.

### 1. Postgres

Create a cluster and start it. The dev setup uses a separate data directory so it
does not disturb an existing Postgres.

```powershell
# once, if the cluster does not exist
initdb -D "$env:LOCALAPPDATA\towncompute-dev\pgdata" -U postgres --auth=scram-sha-256 -W

# start (the start script in section 7 does this too)
New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\towncompute-dev\logs"
pg_ctl -D "$env:LOCALAPPDATA\towncompute-dev\pgdata" -o "-p 5544" -l "$env:LOCALAPPDATA\towncompute-dev\logs\pg.log" start
```

Create the roles and databases. Do not put passwords on the command line in a
shared shell.

```sql
CREATE ROLE towncompute LOGIN PASSWORD '...' CREATEDB;
CREATE DATABASE towncompute_dev OWNER towncompute;
CREATE DATABASE towncompute_test OWNER towncompute;
```

The service tests create a database named `towncompute_test_<pid>_<n>` and drop
it when the test process exits, so a normal run leaves nothing behind. If an
older run was killed before that cleanup, remove the leftovers with the sweep
script: `scripts\drop-old-test-dbs.ps1` prints, without dropping anything, every
matching database whose process id is not running and that has no active
connections; add `-Apply` to drop those one at a time (two seconds apart). Use
`-DatabaseUrl` or `-PsqlPath` if they differ from the defaults: the URL comes
from `TEST_DATABASE_URL` (then `DATABASE_URL`) in `.env`. Give `-PsqlPath` the
full path of your `psql.exe`.

### 2. Router and providers (no extra service)

There is no gateway to install. The service forwards chats itself: LUCID first
(`TOWNCOMPUTE_LUCID_URL`, default `http://127.0.0.1:11435/v1`), then the enabled
providers from **Backup AI services** in the dashboard, in priority order.
Provider keys are entered in the dashboard and sealed with `TOWNCOMPUTE_KEY_ENC_KEY`.
Prices and optional monthly provider budgets are set in the dashboard.

### 3. Member and staff sign-in

Staff use the first-run setup page, then invite staff from **Staff**. Staff can
invite a member from **People**; the invite link is valid for 7 days and the
member sets a password on it. An invite (member or staff) or a staff reset
accepted for an email that already belongs to a person resets that person's
password, hard-deletes their chats that are not locked, ends their old
sessions, and writes an `invite_reset` line to `records_log` with the number of
chats deleted and kept. Locked chats and the chat key stay: the new password does
not open them, the person's backup code does. For an address that already belongs
to a person, only an admin can make or resend a member invite. Accepting an invite
cancels the other open invites for that address. A paused person must be restored
before an invite works. A removed member can be invited again with the same
email address and gets a new, empty account; the old chats do not come back. An invite
link works only while the person who made it may still make it (still active
staff; an admin for staff invites). Removing a staff member keeps their chats and
usage receipts, empties their email address so it can be used for a new account,
and stops the invite links and guest codes they made and nobody used yet. A staff
member who has two-step sign-in is asked for the code before they are signed in.
The first-run setup page answers only this computer and the local network, not
the internet or over Tailscale. Guests redeem a guest invite
and are signed in with a 200-credit, 60-day window. A guest can have at most 3
questions being answered at once. A guest who accepts a member or staff invite
stops being a guest.

### Two-step sign-in, lockout and the staff activity log

**Two-step sign-in (TOTP, RFC 6238).** Staff can turn it on at **Sign-in
security**. The service generates a 160-bit secret, stores it encrypted with the
same AES-256-GCM cipher as provider keys (`staff_two_step`; `TOWNCOMPUTE_KEY_ENC_KEY`),
and confirms it with one 6-digit code. Codes are SHA-1, 6 digits, 30-second
steps; the service accepts the current step and one step either side. An
accepted step is written to `last_used_step`, so the same code cannot be replayed
inside its 30-second window. Ten one-time recovery codes are shown once and
stored as SHA-256 hashes (`staff_recovery_codes`); using one marks it spent.
After the password step the service returns a short-lived challenge
(`login_challenges`, hashed token, 5 minutes) and no session; `/auth/two-step`
exchanges a right code or recovery code for the session cookie. The organization
switch `org_settings.require_two_step` makes setup mandatory: until a staff
member confirms a code, every `/admin` route answers 403
`two_step_setup_required` and the dashboard sends them to **Sign-in security**.
An admin can reset another staff member's two-step sign-in from **Staff**; the
action is recorded.

**Lockout.** Every wrong password inserts a `login_failures` row for the account
(lowercased email, so unknown addresses are counted too) and for the caller's
address. Set `TOWNCOMPUTE_TRUSTED_PROXIES` if you use a reverse proxy, so that
each visitor counts on their own. During the first setup the
message "TownCompute could not tell whether you are on the local network" means a
trusted proxy did not say who the visitor is: open the page through the proxy's
address, or remove `TOWNCOMPUTE_TRUSTED_PROXIES` for the first setup. Five account
failures in 15 minutes, or twenty address failures in 15 minutes, write a
`login_lockouts` row for 15 minutes. A locked sign-in answers 429 with
`code: "locked"` and `minutes_left` before the password is checked; the words
are the same whether or not the email exists. A right password clears the
account counter; a successful password reset clears it as well, and reset links
work while an account is locked. Admins unlock from **Staff**.

**Staff activity.** `staff_audit_log` holds one row per action: actor id and name
snapshot, action name, target, and a JSON detail object. The service writes it;
no route updates or deletes rows. Passwords, API keys and codes are never
stored. `GET /admin/audit` (admin only) returns 100 rows per page, newest first,
filtered by `staff_id` and `action`; `GET /admin/audit.csv` exports the same
filtered rows. A daily job deletes rows older than 365 days, along with old
failure, lockout and challenge rows.

### 4. LUCID

Install LUCID Desktop, or build/run `lucidd` from its repo. Use port 11435 to
avoid Ollama's default 11434. LUCID refuses to listen on anything but localhost.

The developer start script runs it as below. `<root>` is
`%LOCALAPPDATA%\towncompute-dev` unless you give `-Root`:

```powershell
lucidd.exe --mode worker --worker llama-cpp `
  --identity-path <root>\lucid\identity.key `
  --llama-server-binary <path to llama-server.exe> `
  --model-dir <root>\models `
  --listen-address /ip4/127.0.0.1/tcp/4002 `
  --no-default-bootstrap
```

With `LUCIDD_PORT=11435`, it serves the OpenAI-compatible `/v1` API on 11435.
LUCID also reads model files from the folders Ollama and LM Studio already use;
a custom folder must be added to `model_dirs` in `node.toml`.

### 5. TownCompute service

```sh
cd service
cargo run
```

For the developer setup, set `BIND_ADDR=127.0.0.1:8090` so the dashboard proxy
points at the same place. Migrations run automatically. To create a staff
account without the setup screen:

```sh
TOWNCOMPUTE_NEW_STAFF_PASSWORD='...'   cargo run --manifest-path service/Cargo.toml --   create-staff --email you@example.org --name "Your Name"
```

There is also a test-only `reset-test-db` command. It refuses any database whose
name does not contain `test`.

To serve the dashboard and API over HTTPS on the network:

```powershell
$env:BIND_ADDR = '0.0.0.0:8443'
$env:TLS_CERT_PATH = 'C:\path\to\cert.pem'
$env:TLS_KEY_PATH = 'C:\path\to\key.pem'
$env:TOWNCOMPUTE_DASHBOARD_DIR = (Resolve-Path ..\dashboard\dist).Path
cargo run
```

Cookies are `Secure` automatically when TLS is configured. With no TLS paths the
service listens on plain HTTP. Instead of these files, a hub can get and renew
its certificate from Let's Encrypt: use the setup wizard's HTTPS step or
Settings > HTTPS, choose "Automatic certificate (Let's Encrypt)", and follow
"Automatic certificates" above (Hostinger DNS token or port 80, test server
first).

### 6. Dashboard

```sh
cd dashboard
pnpm install
pnpm dev
```

Open http://127.0.0.1:5173. Vite proxies `/auth`, `/admin`, `/setup`, `/me`, `/v1`,
`/feedback` and `/guest/redeem` to the service at `TC_SERVICE_URL` (default `http://127.0.0.1:8090`).

For a production build:

```sh
pnpm build
```

The built files can be served by the service with `TOWNCOMPUTE_DASHBOARD_DIR`
(above), so a member opens one HTTPS address and gets the sign-in page and chat.

### 7. Start and stop the stack

```powershell
.\deploy\dev\start-gateway.ps1
.\deploy\dev\stop-gateway.ps1 -KeepPostgres
```

The start script is idempotent: a port already listening is left alone (so
with an installed TownCompute on this computer, choose other ports with
`-PgPort`, `-LucidPort` and `-P2pPort`). It
keeps PID files under `<root>\run` and logs under `<root>\logs`. If
PostgreSQL, `lucidd` or `llama-server` is not found, it says which one and how
to name it (`-PgBin`, `-Lucidd`, `-LlamaServer`). The stop script also stops
LUCID's child `llama-server`, which otherwise keeps the port bound. Give it the
same `-Root` as the start script.

## How a request flows

1. A member signs in at the dashboard and sends a chat to `/v1/chat/completions`,
   carrying the session cookie. Tools may use a `tc_` bearer key instead.
2. The service finds the person's account and sums this period's spend from its
   own `usage_receipts`.
3. If the account is over its limit and enforcement is on, it returns HTTP 402
   and forwards nothing.
4. On the chat page's own route, the service first runs the
   [web search](#web-search) plan step and, when it finds results, adds them to
   the request.
5. The router sends the request to LUCID first. In local-only mode that is the
   only provider, and the request carries `X-Lucid-Local-Only: 1`.
6. On a connect error, a timeout or a 5xx the router tries the next enabled
   provider, in priority order, unless local-only mode is on or the provider is
   over its monthly budget.
7. The service reads the answer and token usage, prices it from `prices`, saves
   one `usage_receipts` row and streams the answer back. A failed receipt write
   is logged and never fails the chat.

## Adding backup providers

The dashboard's **Backup AI services** screen writes to `overflow_providers`.
The router reads the list on every request; there is no deployment to register.

| Type | Request URL | Other fields |
| --- | --- | --- |
| Inference Co-op | `<base>/chat/completions` | API key required |
| Ollama | `<base>/chat/completions` | key optional |
| OpenAI-compatible | `<base>/chat/completions` | key optional |
| Azure OpenAI | `<base>/openai/deployments/<model>/chat/completions?api-version=` | `api-key` header; key required |

Fallback order is the `priority` column, 1 first. The dashboard's up and down
arrows rewrite it. Each provider may have a monthly budget in credits; at the cap
it is skipped and a `router_events` row records the refusal.

## Local-only mode

`org_settings.local_only` (dashboard: **Monthly allowance** → **Settings** →
**Local-only mode**) turns backups off for the whole organization. The env
override `TOWNCOMPUTE_LOCAL_ONLY=1` forces it on for the life of the process and
makes the setting read-only; the API then rejects a request that turns it off.

When it is on:

- The router sends only to LUCID, with `X-Lucid-Local-Only: 1`. Web search is
  off: no plan call, no search and no page fetch, so answers come without
  sources (see [Web search](#web-search)).
- No backup provider is tried, even if one is enabled in the table.
- A request whose model belongs to a backup provider is refused with HTTP 403
  "This organization runs in local-only mode."
- Usage rows record `served_by = 'lucid'`.
- The **Backup AI services** screen shows "Off: local-only mode" and cannot
  add providers; the API refuses provider create/update too.

## Web search

A hub can search the web for a member's question and answer from what it finds.
It is automatic: members have no switch. Search is on when
`TOWNCOMPUTE_SEARCH_URL` is set. The hub installers (Windows, Linux, macOS) set
it to a SearXNG server they bundle. A helper does not run one.

### How it works

1. A member sends a message on the chat page (`POST /me/chats/:id/messages`).
   Only that route searches. A client that calls `/v1/chat/completions` with a
   `tc_` key gets no web search, and neither does the chat page when the
   organization keeps no chat history (it then uses `/v1/chat/completions`).
2. **The plan step.** The service asks a model for a one-line plan: `NO_SEARCH`
   or `SEARCH: <phrase 1> | <phrase 2>` (one or two short phrases of 2 to 120
   characters). The call uses only the organization's own AI, never a backup
   provider, has a 12-second limit, no tools and `max_tokens` 80. If
   it fails, is too slow or cannot be parsed, a keyword rule with no model
   decides instead.
3. **The search.** Each phrase goes to SearXNG (`/search?format=json`, 8-second
   limit, top 5 results). Results are cached for ten minutes by phrase.
   Results from the two phrases are merged and social sites are dropped.
4. **The pages.** The service opens up to 3 of the top pages, 5 seconds each and
   at most 1.5 MB each, keeps the best short passages (at most 6 in total) and
   puts them in front of the question as untrusted data for that one request.
   They are not stored; only the titles, links and snippets are saved with the
   answer. The whole search has a 20-second budget.
5. The model answers with `[n]` citations. The chat page shows
   "Searched the web for: ..." and a **Sources** list. If nothing came back, it
   says "No web results; answered without search."

The plan call is not a member chat: it writes no usage receipt, so it is not
charged to the member's allowance. In local-only mode it does not run at all.

### Limits and guards

- **Hub-wide rate limit:** at most 30 searches per minute in total, counted when
  a phrase goes to SearXNG (a cached phrase does not count). Over the limit,
  the answer comes without search.
- **Page fetch guard (SSRF).** Only `http` and `https`. The host is resolved
  once and the connection is pinned to that address, so a second DNS answer
  cannot switch it to a private one. Loopback, private, link-local, unspecified,
  carrier-grade NAT (`100.64.0.0/10`), multicast, IPv6 unique-local, NAT64 and
  6to4 addresses are refused. Each redirect (at most 3) goes through the same check. Only
  `text/html` and `text/plain` pages are read.
- **Where searches go from.** SearXNG queries the public search engines for the
  hub, so the search phrases leave from the hub's own internet address. The
  bundled settings turn on Bing, Yahoo, Mojeek, Startpage and Wikipedia and
  leave DuckDuckGo and Brave off, because those refuse automated queries. The
  member's name is not sent, but the phrases come from the member's question.
- **Local-only mode turns web search off.** No plan call, no search and no page
  fetch happen; the answer comes without sources. To run a hub with no web
  search at all, set `TOWNCOMPUTE_SEARCH_URL=` with nothing after it and keep the
  line.

### Settings

| Setting | Where | Meaning |
| --- | --- | --- |
| `TOWNCOMPUTE_SEARCH_URL` | `hub.env` | SearXNG base URL. The installers write `http://127.0.0.1:<port>`; a configure run of a hub keeps an empty value or another server's address, and only the bundled address follows the port. A helper conversion removes it. |
| `TOWNCOMPUTE_SEARXNG_PORT` | `hub.env` | The loopback port the bundled SearXNG listens on. Default 18888. The installers read it; the service does not. |
| `TOWNCOMPUTE_SEARCH_PLAN_MODEL` | `hub.env` | Optional small model for the plan step. Empty or unset uses the member's model. The installers keep a value you set. |

### The bundled server on each system

SearXNG is a pinned commit (version string `2026.12.6+4101794`) with its own
CPython 3.12 and a locked set of Python packages checked by SHA-256. No Python
is installed on the system. It binds `127.0.0.1` only, so no firewall rule is
needed.

| | Windows | Linux (.deb) | macOS (.pkg) |
| --- | --- | --- | --- |
| Program files | `C:\Program Files\TownCompute\searxng\` | `/opt/towncompute/searxng/` | `/usr/local/towncompute/searxng/` |
| Settings (holds a generated secret) | `%ProgramData%\TownCompute\searxng\settings.yml` | `/var/lib/towncompute/searxng/settings.yml` | `/Library/Application Support/TownCompute/searxng/settings.yml` |
| Started by | the `TownComputeHub` supervisor, with the service | `towncompute-searxng.service` | launchd job `org.towncompute.searxng` |
| Log | `%ProgramData%\TownCompute\logs\searxng-<date>-<time>.log` | `journalctl -u towncompute-searxng` | `/Library/Logs/TownCompute/searxng.log` |

### Check that it works

Look for the setting, then ask SearXNG directly (use your port if it is not
18888):

```sh
# Linux or macOS
sudo grep -E '^TOWNCOMPUTE_SEARCH' /etc/towncompute/hub.env        # macOS: /usr/local/etc/towncompute/hub.env
curl -s -o /dev/null -w '%{http_code}\n' 'http://127.0.0.1:18888/search?q=test&format=json'
```

```powershell
# Windows
Select-String -Path "$env:ProgramData\TownCompute\config\hub.env" -Pattern '^TOWNCOMPUTE_SEARCH'
(Invoke-WebRequest 'http://127.0.0.1:18888/search?q=test&format=json' -UseBasicParsing).StatusCode
```

`200` means SearXNG is up. Then ask the chat page for something current, such as
"What is the weather in <your town> today?". The answer should list sources. If
it says "No web results", read the SearXNG log and the service log (the service
logs `web search plan` and `web search plan chosen` lines with the planner
(`model` or `keywords`) and the number of phrases; the phrases themselves are
not logged).

Common causes: SearXNG is not running (restart the unit, job or hub), the port in
`hub.env` does not match `settings.yml`, the hub has no internet access, a
search engine is refusing queries for a while (SearXNG tries several), or more
than 30 searches ran in a minute.

### Make web search lighter

Every web search first asks a model for a short plan. By default that is the
member's own model, so planning shares its queue with answers. Set
`TOWNCOMPUTE_SEARCH_PLAN_MODEL` in the hub's env file to a small model your
helpers serve, such as `granite4.2-3b`, and planning uses that model instead;
unset or empty keeps the member's model.
In a load test that sent every question through the planning step (the
search itself was simulated; a hub with helper computers), a small planner
kept 72 members answered (p95 47 s) where planning on the big model failed
about 9% of questions. The hub runs at most 30 web searches per minute in
total; a question over that limit is answered without search.

## Allowance engine rules

- Each account has a **join day**: the day of the month it was created.
- The period starts on that day each month. A short month uses its last day.
- `balance = allowance + top-up credit - spend in the period`.
- The monthly allowance renews once per period. Renewal is idempotent.
- Top-up credit does not expire and is added on top of the allowance. It is
  used only after a period's allowance, so spend past a completed period's
  allowance draws it down once instead of adding it again every month.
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

Spend source: both the live check and the allowance listing sum the service's
own `usage_receipts` within the current period.

## Receipts and the route headers

The router reads these LUCID response headers and the service saves them with
each usage row.

| Header | Saved as | Meaning |
| --- | --- | --- |
| `X-Lucid-Routed-Via` | `x_lucid_routed_via` | `local` or `peer`. |
| `X-Lucid-Trust-Label` | `x_lucid_trust_label` | The trust label LUCID assigned. |
| `X-Lucid-Receipt-Verified` | `x_lucid_receipt_verified` | Whether the receipt verified. |
| `X-Phase-Receipt` | `x_phase_receipt` | The receipt value. |
| `X-Lucid-Route` | `x_lucid_route` | The route LUCID took. |
| `X-Lucid-Verification` | `x_lucid_verification` | The verification value. |
| `X-Lucid-Route-Explanation` | `x_lucid_route_explanation` | A plain explanation of the route, capped at 500 characters. |

`X-Lucid-Receipt-Verified` appears **only on peer-routed requests**. A local
answer has no receipt to verify, so an empty value there is normal and is not an
error. The verification value in the answer's final chunk (the one with
`finish_reason`) is the final one and is what the service stores; the value in
the stream's start headers is only a preview and may say `remote-pending`. If
the final frame reports a verification error, the answer counts as failed: it is
not billed and not stored.

Two limits worth knowing. GPU pooling (split models) uses llama.cpp RPC, which
is not built for untrusted networks: pool only computers your organization owns
and runs. A signed receipt shows which computer answered and that the answer was
not changed on the way; it does not prove which model ran or that the answer is
correct.

The service also records `served_by`: `lucid` for the local engine, otherwise
the backup provider's label.

## Backups

The dashboard makes a nightly backup, checks that a backup restores, and can
make one on demand. All three need `pg_dump` and `pg_restore` from the same
PostgreSQL major version as the server (18 in the dev setup, 17 in the Windows
installer). Set
`TOWNCOMPUTE_PG_BIN_DIR` to the folder that holds them; the installer will set
it. Without it the service looks on `PATH`.

Backups are written to the folder chosen in **Settings → Backups** as
`towncompute-YYYYMMDD-HHMMSS.dump` (`pg_dump -Fc`). Once a day the service
deletes files older than `backup_keep_days` days (default 14), also when nightly
backups are off or the last backup failed. It always keeps the newest backup that
can be read, and any newer one; if it can read none, it deletes nothing. It
deletes only files on its own list of backups that match that exact name shape in
that folder; System status says when old backups are not cleaned up. A backup
that stops writing for 10 minutes is stopped and reported as failed.

Give each hub its own backup folder: two hubs can share one, but a test hub
made from a copy of the database must use another folder, because it knows the
same file names.
After a restore, the restored database does not list copies made after the one
you restored, so they are never deleted automatically: delete them by hand. The database password is passed to the child
process through `PGPASSWORD`; it never appears on a command line or in a log.

"Check this backup" restores into a brand-new database named
`towncompute_restore_check_<random>`, counts people, chats and usage rows, and
drops it again. It never restores over the live database.

### Restoring for real

There is no "restore over the live database" button. Use the CLI and a new
database name:

```sh
towncompute-service restore --file "<folder>\towncompute-20261204-023000.dump" --into towncompute_restored
```

The command refuses a database that already exists. To switch to the restored
copy:

1. Stop the TownCompute service.
2. Point its `DATABASE_URL` at the new database (same host, user and password,
   different database name).
3. Start the service and sign in.

Backups do not contain `TOWNCOMPUTE_KEY_ENC_KEY`. Keep a copy of the key
separately. Without it, saved backup-provider keys and the email password must
be entered again after a restore. Back up the `.env` file separately and
securely for the same reason.

The older hand-run commands still work:

```sh
pg_dump -h 127.0.0.1 -p 5544 -U towncompute -Fc towncompute_dev > towncompute_dev.dump
pg_restore -h 127.0.0.1 -p 5544 -U towncompute -d towncompute_dev towncompute_dev.dump
```

## Logs

| Part | Where |
| --- | --- |
| Start script (developer setup) | `%LOCALAPPDATA%\towncompute-dev\logs\` (`pg.log`, `lucidd.out`, `lucidd.err`) |
| Windows installer | `%ProgramData%\TownCompute\logs\` (service, LUCID, `searxng-<date>-<time>.log`, `update-prep.log`) |
| Linux package | journald: `journalctl -u towncompute -u towncompute-lucid -u towncompute-searxng` |
| macOS package | `/Library/Logs/TownCompute/` (`service.log`, `lucid.log`, `searxng.log`) |
| TownCompute service | standard output; `RUST_LOG` controls the level (default `info`) |

The service logs a failed receipt write but keeps serving the chat. Check for
`failed to save usage receipt` when Activity looks incomplete. Service logs do
not include chat questions, answers, search phrases or upstream error bodies.

## Updating TownCompute

Admins update from the dashboard: **Settings > Updates**.

- **Check for updates** reads the project's release page
  (`https://api.github.com/repos/forkcommons/towncompute/releases/latest`). It
  compares the published version with the running one and says **Up to date**,
  **Version X is available** (with a link to the release notes), or **No
  releases are published yet**. A fork or a test can point at another address
  by saving `updates_source_url` in `org_settings` or by setting
  `TOWNCOMPUTE_RELEASES_URL`.
- **Download** fetches the installer for this system (Windows `.exe`, Linux
  `.deb`, macOS `.pkg`) and the release's `SHA256SUMS`. The SHA-256 is checked
  before the file is kept; a bad download is deleted. Files are kept in
  `<data dir>/updates`.
- A downloaded installer must be the version it says it is, or it is not
  started.
- **Install update** (Windows, v1) warns "TownCompute will stop for about a
  minute while it updates. Members' chats in progress will stop." It then
  starts the downloaded installer silently (`/VERYSILENT /SUPPRESSMSGBOXES
  /NORESTART`, keeping the installed hub or helper mode) through a one-time
  scheduled task, so the install finishes even though the service stops. Before
  it replaces any file, the new installer runs its own copy of `update-prep.ps1`
  (carried inside the installer, because the old copy on disk has no such
  step). It stops the boot task and supervisor, LUCID and the processes LUCID
  started, the service, the web search server and anything else still running
  from the install folder, then the Postgres service. It finds each process by
  its path under the install folder, never by name alone. The installer starts
  everything again afterwards. If a part will not stop, the installer stops
  with "TownCompute could not stop its running parts" and
  points to `%ProgramData%\TownCompute\logs\update-prep.log`. 

  **Linux and macOS: from version 0.1.4.** The service runs
  as an unprivileged account and is never given root or sudo. Instead the
  package installs a small root-owned trigger. The service verifies the
  downloaded file as above, then writes a request,
  `<data dir>/updates/install-request.json` (file name and expected SHA-256),
  and the screen shows the same warning and then the progress. On Linux the
  systemd path unit `towncompute-update.path` (enabled by the package) starts
  the one-shot `towncompute-update.service`; on macOS the LaunchDaemon
  `org.towncompute.update` (`WatchPaths` on the request file) does the same.
  Both run `towncompute-apply-update` as root, which trusts nothing in the
  request except as a hint:

  1. It accepts only a plain file name (no slash, no `..`) of the right form
     (`towncompute_<version>_<arch>.deb`, `TownCompute-<version>-<arch>.pkg`),
     only in the updates folder, only a regular file (not a symlink).
  2. It copies the file into a root-only temporary folder and checks that copy,
     so the file cannot change between the check and the install.
  3. It downloads `SHA256SUMS.txt` for that version itself, over HTTPS, from
     the GitHub release (`https://github.com/forkcommons/towncompute/releases/download/v<version>/SHA256SUMS.txt`)
     and compares the copy's SHA-256 with it. On Linux, when a release public
     key is installed (the package installs one), it also requires a valid
     signature over that list (`SHA256SUMS.txt.sig`).
  4. Linux: the package must be named `towncompute` and be newer than the
     installed one (`dpkg-deb -f`, `dpkg --compare-versions`); it installs
     with `apt-get install -y`, so dependencies are fetched. macOS:
     `pkgutil --check-signature` must show "Developer ID Installer: SCOTT
     GREGORY CONVERSE", `spctl --assess --type install` must accept it
     (notarized), and it must be newer than the installed package; it installs
     with `installer -pkg <copy> -target /`.
  5. It writes a result (`running`, `done` or `failed`, with one plain-English
     line) to a root-owned folder the service can read
     (`/run/towncompute-update/install-result.json` on Linux,
     `/var/run/towncompute-update/install-result.json` on macOS). The
     Settings > Updates screen reads it through `GET /admin/updates`
     (`install_progress`). The request file is removed as soon as it is read.

  The package upgrade runs from this root job, not from the service, so it is
  not stopped when the hub restarts; the package scripts never stop or reload
  the trigger. For testing before a release, a root-owned file
  `/etc/towncompute/update-source` (macOS:
  `/usr/local/etc/towncompute/update-source`) can hold another address for the
  release downloads (https, or `http://127.0.0.1` for a local test). The script
  ignores it unless root owns it and nobody else can write it, so the service
  account cannot point it elsewhere. If the trigger is not installed (an older
  install), **Install update** still shows the one command to run, for example
  `sudo dpkg -i "<file>"`; versions 0.1.2 and 0.1.3 install the update by hand
  once this way.
  CI (`deploy/tests/apply-update.test.sh`, `deploy/linux/ci-test.sh`,
  `deploy/macos/ci-test.sh`) proves the script refuses a bad name, a symlink, a
  wrong checksum and an unsafe source file, and on Linux runs a real
  older-to-newer upgrade through the trigger.

  **One at a time, checked again.** The service runs one download, install or go
  back at a time and answers 409 to a second request. On Windows it checks the
  downloaded installer's Authenticode signature (the publisher's whole name, and
  says whether the check failed or could not be made), and checks it again right
  before installing or going back. If the installer's setup step fails, the
  update status says so.

- **Helpers (from 0.1.5).** Each helper runs `towncompute-service helper-agent`
  every 15 minutes. It asks its hub for the hub's version
  (`GET /helper/target-version`), reports its own (`POST /helper/report`), and
  when the hub is newer it downloads that release from GitHub, checks
  `SHA256SUMS.txt` (and the Authenticode signature on Windows) and installs it. On Linux, from 0.1.7, it also requires a valid signature over `SHA256SUMS.txt` (`SHA256SUMS.txt.sig`) from the project's release key.
  It never goes past the hub's version and never goes back, and it stays a
  helper and keeps its join. Helpers on 0.1.4 or older need one update by hand;
  after that they follow the hub. The hub's list of helper versions can lag one
  check (15 minutes), because a helper reports before it updates. The agent logs
  to `/var/log/towncompute-update.log` on Linux,
  `/Library/Logs/TownCompute/update.log` on macOS, and
  `C:\ProgramData\TownCompute\logs\helper-agent.log` on Windows.

- **Go back to version X** (Windows only, staff admin only) reinstalls the
  previous version and restores the database from the backup taken just before
  the update. Before scheduling an install, the service runs `pg_dump` and
  records the backup (marked "Before update to X") plus the older verified
  installer in `org_settings` (`previous_version`, `previous_installer`,
  `previous_installer_sha256`, `pre_update_backup_id`). The updates folder
  keeps exactly two installers: the new one and the previous one. The
  button is normally not offered after the first update from the page, because
  it needs an older verified download in the updates folder. Going back
  asks for confirmation because chats and other changes made since the backup
  are lost. A scheduled task runs `scripts\update-rollback.ps1`, which stops
  the hub, starts Postgres, restores the backup with `pg_restore` into a new
  database, puts that in the place of the live one and then runs the previous
  installer silently. When a step fails, the live database is put back and the
  hub starts again on the current version; `logs\update-rollback.log` says why.
  If the previous installer stopped halfway, program files can be missing: run
  the installer of the newer version again. Its data is still there.
  A backup folder must be set, or there is no backup to go back to. The restore must finish before the
  older service starts: an older version cannot read a database that newer
  migrations changed, which is why the pre-update backup is required. Without
  a previous installer (with its checksum) or a usable backup the button refuses
  and changes nothing. Going back to 0.1.15 rewrites `hub.env`; see
  [Settings that updates keep](#settings-that-updates-keep). On Linux and macOS the screen says going back is only available on
  Windows for now.

The daily check is on by default (**Check for updates once a day**). It only
reads the release page and shows a small **Update available** line to admins.
Nothing is ever downloaded or installed automatically.

The running version is the `TOWNCOMPUTE_VERSION` environment variable when the
installer sets one, otherwise the version compiled into the service.

## Sending a support bundle

An admin can download one file from **Settings > Support**: **Download support
bundle**. It is a `.tar.gz` (no ZIP writer is in the dependency lock file).

It contains:

| File | Contents |
| --- | --- |
| `version.txt` | TownCompute version, system and data folder |
| `lucid-source.txt` | LUCID's `SOURCE.txt` build record |
| `hardware-check.json` | The installer's hardware check |
| `status-command.txt` | `hubctl status` or `towncompute-status` output |
| `system-status.json` | The System status report |
| `logs/*.log` | The last 500 lines of the service, supervisor and LUCID logs |
| `org-settings.json` | Organization settings with secrets removed |
| `README.txt` | This list, and what was removed |

Removed before writing: passwords, API keys, tokens (including LUCID control
tokens and join codes), the encryption key, the SMTP password, session ids and
every member email address (replaced with `member-1`, `member-2`, ...). Chats,
member records and other personal data are never collected. Each download is
recorded in the staff activity log.

## Upgrading

1. Back up the database and the `.env` file.
2. Stop the stack.
3. Update the code and rebuild: `cargo build --release` in `service/`, and
   `pnpm install && pnpm build` in `dashboard/`.
4. Start the service. It applies any new migrations automatically.
5. Confirm that `/health` returns `{"status":"ok"}` on the new build.

Do not edit an applied migration. Add a new one.

## Troubleshooting

### An app made for Ollama does not work

The service accepts the Ollama-only fields `think`, `keep_alive` and
`options.num_ctx` on `POST /v1/chat/completions` and does not pass them on
(`think: false` also removes reasoning text from the answer). It does not serve
Ollama's own `/api/chat` route, so point the app at the OpenAI-style route. The
engine sets the context size, so a very long request can still be too big for
the model.

### Answers never show sources

See [Check that it works](#check-that-it-works) under Web search. Also remember
that only the chat page's own route searches, and the plan step may decide
`NO_SEARCH` for questions that need no current facts.

### The service cannot reach LUCID

Chats return HTTP 503. Check the LUCID process and `TOWNCOMPUTE_LUCID_URL` (or
the `lucid_base_url` organization setting). The detail is in the service log;
the caller only sees a friendly message.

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

### A member cannot chat

The member is not signed in, or the account has no `tc_` key for a tool. Check
that the session cookie is present and that **People** shows the person and
their account.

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
  hours. It is `Secure` automatically when TLS is configured.
- **Per-person tool keys** are `tc_` + 32 random bytes; only the SHA-256 hash is
  stored. **Provider keys** are encrypted with AES-256-GCM and a 12-byte nonce
  using `TOWNCOMPUTE_KEY_ENC_KEY`; provider rows keep only the last four
  characters in clear text.
- **Invite and guest tokens** are 32 random bytes; only their SHA-256 hash is
  stored. Staff invites last 7 days and work once, and only while the person who
  made the link may still make it.
- **Password reset links** use only a dashboard origin remembered in
  `known_origins`. Only an admin sets an origin: when an admin makes an invite
  or signs in (including the two-step sign-in). A plain staff invite does not.
  An unauthenticated request cannot choose the address in the link; when the
  requested origin is not known, the service uses its most recent non-loopback
  origin, then the most recent loopback origin, and when no origin is known no
  email is sent.
- **Two-step secrets** are encrypted with the same AES-256-GCM key as provider
  keys. Recovery codes and sign-in challenges are stored as SHA-256 hashes only.
  A used TOTP step is remembered so a code cannot be replayed in its window.
- **Saved chats of members and guests** are sealed with a libsodium sealed box
  (X25519, XSalsa20-Poly1305) before they are written: `chats.title`,
  `chat_messages.content` and `chat_messages.sources`, marked `sealed`. The
  browser makes the key pair. The service stores the public key and the private
  key in two locked copies (`chat_keys`): one under a key made from the password
  (Argon2id, 64 MiB, 3 passes) and one under a 140-bit backup code. Counts
  and dates are not hidden. Staff chats are plain and exportable. Chats a person
  wrote before joining the staff (`chats.before_staff`) stay private: they are
  never exported and never continued.
- **The open private key** is in the browser's local storage while a person is
  signed in. It is deleted at sign-out, when the session has ended, and when
  another person signs in. A guest's only key, of which the service has no locked
  copy, is deleted at the guest's own sign-out, or when another person signs in
  over the guest's live session and confirms the warning. It stays when the
  session has already ended, because the guest may have a password by then. The
  service returns the locked chats only to that guest's own session.
- **Chats that no sign-in will lock** belong to removed members and to guests whose
  access ended. `GET /admin/records/settings` counts them apart, and
  `POST /admin/records/unlocked-chats/delete` deletes them after a confirmation
  and logs `delete_unlocked`. A person who starts over is logged as `start_over`.
- **The page sends the earlier messages** of a locked chat with each question
  (`history`, up to 256 KB), because the service cannot read them. The service
  reads the question and that history while the AI answers and writes neither to
  its log.
- **When old chats are locked** (a member's or guest's first chat page after the
  update), the change is one transaction, followed by a `VACUUM` of both tables.
  PostgreSQL can keep old rows on disk until it reuses the space, and backups
  made earlier still have the plain text until they age out.
- **What the lock does not cover:** changed hub software, or a database changed on
  purpose while a member uses the hub, can capture new chats. A copy of the
  database lets someone try to guess a weak password.
- **Wrong-password counters** live in Postgres (`login_failures`,
  `login_lockouts`), so a restart does not clear them. Locking never answers
  differently for a real and a made-up email address.
- **No route returns key material.** The dashboard shows whether a key exists and
  its last four characters, never the key.
- **The chat path accepts** a signed-in session cookie (staff, member or guest)
  or a `tc_` bearer key. The old shared app token and `X-TownCompute-User` header
  are gone. Missing or unknown callers get 401.
- **Staff, members and guests can sign in.** `/admin` routes require a staff
  session; member and guest sessions get 401 there.
- **Network exposure** is controlled by `BIND_ADDR` plus TLS. Cookies are
  `Secure` when TLS is on, and cookie-authenticated POSTs with an `Origin` must
  match the request's `Host`.

## Install with an agent or a script

[install-manifest.json](../../install-manifest.json) in the repository lists the
`0.2.0` downloads for a program that installs without clicking. These commands
are for release `0.2.0`.

Silent install, main hub:

- Windows, from a command prompt run as administrator, in the download folder:
  `TownCompute-Setup-0.2.0.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /MODE=hub`
- Linux: `sudo apt-get install -y ./towncompute_0.2.0_amd64.deb`
- macOS: `sudo installer -pkg TownCompute-0.2.0-arm64.pkg -target /`

First administrator without the setup screen. `create-staff` needs
`DATABASE_URL` and `TOWNCOMPUTE_KEY_ENC_KEY` from the hub's `hub.env`; each
command below loads only those two and prints neither. An existing person with
the same email becomes an administrator.

Windows (PowerShell run as administrator):

```powershell
$env:TOWNCOMPUTE_NEW_STAFF_PASSWORD = '<a strong password>'
Get-Content "$env:ProgramData\TownCompute\config\hub.env" | Where-Object { $_ -match '^(DATABASE_URL|TOWNCOMPUTE_KEY_ENC_KEY)=' } | ForEach-Object { $name, $value = $_ -split '=', 2; Set-Item "env:$name" $value }; & "$env:ProgramFiles\TownCompute\service\towncompute-service.exe" create-staff --email you@example.org --name "Your Name"
Remove-Item env:TOWNCOMPUTE_NEW_STAFF_PASSWORD, env:DATABASE_URL, env:TOWNCOMPUTE_KEY_ENC_KEY
```

Linux:

```sh
read -rs TOWNCOMPUTE_NEW_STAFF_PASSWORD && export TOWNCOMPUTE_NEW_STAFF_PASSWORD
sudo --preserve-env=TOWNCOMPUTE_NEW_STAFF_PASSWORD sh -c 'for k in DATABASE_URL TOWNCOMPUTE_KEY_ENC_KEY; do export "$k=$(sed -n "s/^$k=//p" /etc/towncompute/hub.env)"; done; exec /opt/towncompute/service/towncompute-service create-staff --email you@example.org --name "Your Name"'
unset TOWNCOMPUTE_NEW_STAFF_PASSWORD
```

macOS:

```sh
read -rs TOWNCOMPUTE_NEW_STAFF_PASSWORD && export TOWNCOMPUTE_NEW_STAFF_PASSWORD
sudo --preserve-env=TOWNCOMPUTE_NEW_STAFF_PASSWORD sh -c 'for k in DATABASE_URL TOWNCOMPUTE_KEY_ENC_KEY; do export "$k=$(sed -n "s/^$k=//p" /usr/local/etc/towncompute/hub.env)"; done; exec /usr/local/towncompute/service/towncompute-service create-staff --email you@example.org --name "Your Name"'
unset TOWNCOMPUTE_NEW_STAFF_PASSWORD
```

`GET /health` on a running hub answers `{"status":"ok"}`.

Release `0.2.0` has no `doctor` command and no agent endpoints. The work for a
later release is described in [docs/AGENT-API.md](../AGENT-API.md).

## Licensing

TownCompute is licensed under the **GNU Affero General Public License v3.0 or
later** (AGPL-3.0-or-later); see `LICENSE`. For an organization running
TownCompute for its members, that means: you may run, study, change and share
it freely, and if you modify it and offer the modified version to others over a
network, you must offer them your modified source. Running an unmodified copy
for your own members carries no extra obligation. `NOTICE` lists the bundled
and depended-on third-party parts and their licenses.

## What is not built yet

- Automatic HTTPS certificates with a DNS provider other than Hostinger.
  Cloudflare is not supported yet; use the port 80 http-01 challenge or
  Hostinger DNS.
- Library-card sign-in for the chat page.
