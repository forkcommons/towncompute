# Changelog

All notable changes to TownCompute are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[semantic versioning](https://semver.org/). Release notes with download links:
[docs/releases/v0.2.0.md](docs/releases/v0.2.0.md).

## [Unreleased]

### Added

- **ForkCommons Agent-Ready Standard v1.0 (Level 3 on `main`).**
  - Public read-only discovery endpoints (`/robots.txt` with `Content-Signal`, `/llms.txt`, `/api/public/info`, and `/api/public/openapi.json` covering only the five public and health routes).
  - Hard human-only gate middleware rejecting `tc_agent_` Bearer tokens (including repeated whitespace and case variants) with `403 human_only_gate` on every endpoint outside `/agent/mcp`.
  - Streamable HTTP JSON-RPC 2.0 delegated MCP endpoint (`POST /agent/mcp`, disabled by default) with scoped, expirable, revocable `tc_agent_` Bearer tokens (`read:health`, `read:models`, `read:usage`), constant-time SHA-256 verification, 64 KiB body cap, monotonic 4096-key bounded rate limits, unattributed in-memory `ping_count`, and zero-disk-churn in-memory `rejected_summary`.
  - Admin-only operator API (`/admin/agent-access*`) and dashboard UI (**Settings → Agent access**) with locked, atomic, fail-closed `<data_dir>/agent-access.json` storage (copy-before-write quarantine on corruption, transient I/O protection).
  - Non-mutating `towncompute-service doctor --json` diagnostic CLI command.
  - Root `install-manifest.json` (honestly declaring `agent_readiness_level: 1` for downloadable `v0.2.0` and `unreleased_main_level: 3` for `main`), CI validation workflow (`.github/workflows/agent-manifest.yml`), and API reference (`docs/AGENT-API.md`).

## [0.2.0] - 2026-12-31

### Security

- This release has security fixes. Please update soon.
- **Windows hubs: renew stored secrets after updating.** This release tightens
  who can read files on a Windows hub. The steps are in the
  [release notes](docs/releases/v0.2.0.md#windows-hubs-renew-these-after-the-update).

### Added

- **Reset a member's password from People** (admins).
- **The privacy notice says where a question can go.**
- **HTTPS warnings.** "Not now" says what can be read on your network, and
  staff pages say so while they are open over plain HTTP.
- **Licence texts and library sources.** Installers carry
  `THIRD_PARTY_LICENSES.txt` and the list of libraries inside the bundled parts,
  with licence texts; Linux and macOS packages also carry those of SearXNG and
  Python. The release page carries the source code of the LGPL and MPL-2.0
  libraries.
- `SECURITY.md` says how to report a weakness in private.

### Changed

- **Removing a staff member keeps their chats and usage records.** The records
  log gets a line, unused invite links and guest codes they made stop working,
  and the address can be invited again as a new account.
- **A removed member or staff member can be invited again** with the same email
  address and gets a new, empty account. The old chats do not come back. This
  includes members removed before this version.
- **A guest who accepts a member or staff invite stops being a guest:** no
  guest limit and no end date; usage history stays. Guests who had already
  accepted one now have that account in full and keep their password.
- **A new helper can be used by the hub even when it had no model at the time it
  joined.** Before, the join said "Joined" and the hub could not use it. The hub
  and the helper both need 0.2.0; with an older hub the join command now waits for
  the AI engine and says so when it does not work.
- **A join says "Joined" only when the hub has approved it.** On Windows a failed
  join now puts the old settings back, as on Linux and macOS. On all three the AI
  engine then runs without the address of the other hub.
- **A refused join code shows the reason** on Linux and macOS.
- **A join code names an address of the hub that other computers can reach.** Before,
  it could name the address of a virtual machine adapter. Then the helper could not
  finish the join and did not get updates. Join such a helper again with a new code.
- **A guest can have 3 questions being answered at once.**
- **The records log shows member removals.** Administrators see the address a
  removed person had.
- **Invite links and guest codes** work only while the person who made them may
  still make them. Accepting an invite closes the other open invites for that
  address. An invite cannot leave a hub without an admin.
- **A paused person must be restored before an invite works.**
- **First setup** works on the main computer or from the same local network.
- **Two-step sign-in.** When it is required, it must be set up before staff can
  act. A staff invite or password reset for a person with two-step sign-in asks
  for the code.
- **Behind a reverse proxy**, a trusted proxy must send `X-Forwarded-For`; if it
  also sends `X-Real-IP`, both must name the same visitor.
- **Updates.** The Windows hub checks the publisher's signature and the version
  of an update before it uses it.
- Planning a web search uses your own AI only, never a backup service.
- **Automatic deletion** counts from the last new question in a chat.
- **Backups.** Old copies are cleared once a day, also after a failed backup.
  Only this hub's own copies are deleted, and the newest readable one and
  anything newer stay. A backup that stops writing for 10 minutes is stopped.
  "Back up now" and updates do not wait for the clean-up. System status and the
  Backups screen say what is and is not deleted.
- Changing the backup folder clears the warning about old backups.
- **Updates keep the hub settings an administrator added**, the web search
  choice and the listening address.
- **A hub that listens only on its own computer** makes no join code and removes
  the dashboard firewall rules it made. Status output and join codes show the
  address the hub listens on.
- **Activity** says which computers answered and shows every use of a backup
  service. Answers from Strata on another computer count as another computer.
  Routing events are kept 90 days.
- A new admin goes straight to the setup wizard. Setup and Settings say how to
  restart the hub and where the key file is.
- Field borders are easier to see, and more member pages are in Spanish.
- Certificates are read with a maintained library.
- The Windows installer leaves out PostgreSQL's Stack Builder and its unused
  libcurl library, and takes the Visual C++ files from Visual Studio's
  redistributable folder. The Linux package has no Berkeley DB, and its home
  page is the TownCompute repository.
- The developer start and stop scripts find PostgreSQL, LUCID and llama.cpp,
  take other ports, and say what is missing.

### Fixed

- Joining a hub works with HTTPS on.
- **Join codes name the hub's certificate.** With HTTPS, the helper checks it
  while it joins. If the join command says "Make a new code on the hub and join
  again", do that.
- A join that finds another one running names the lock folder (Linux and macOS).
- A failed join on Linux leaves the settings as they were.
- A Windows helper on a new PC can run its update task: the Visual C++ runtime
  is installed beside the TownCompute program.
- Only one update download, install or go back runs at a time, and an
  incomplete download is reported as failed.
- A failed setup step is shown: by the Windows installer (with the log, exit
  code 9) and in the update status.
- The Windows dashboard shortcut works without administrator rights and opens
  the right page on an HTTPS hub.
- Linux opens a saved HTTPS port at the next configure run. The Linux firewall
  step keeps an administrator's deny rule and closes ports TownCompute opened
  and no longer uses.
- A certificate on an allowed network share can be saved after it is checked.
- Downloads, copy buttons, early chat errors and sign-in pages behave correctly,
  also over plain HTTP and when the hub does not answer. An interrupted model
  download says so.
- Settings take no input until the saved values are shown.
- "I agree" on the welcome page goes to sign-in when the session has ended.
- Members see "too many questions open" and "the notice changed" in their
  language.
- Helper setup does not say "ready" when it has lost contact.
- A refused first setup or helper join says why.
- An invite for a paused account is refused in plain words.
- The HTTPS restart notice stays after a page reload, and a busy hub does not
  sign you out.
- Two hubs that share a backup folder never write the same file.
- Task Scheduler calls and the signature check have time limits.
- On macOS an update stops on `~` or `$VAR` in a kept `hub.env` line, and `1`
  with a space after it counts as `1`.
- Test connection waits until changes are saved.
- The developer stop script no longer stops a PostgreSQL that was already
  running.

## [0.1.15] - 2026-12-27

### Security

- **Windows: only administrators can use the data folder.** The installer now
  gives `C:\ProgramData\TownCompute` to Windows itself and to administrators
  only, on every install and update, and corrects older files in it.

### Changed

- **Windows: `hubctl.ps1` commands need PowerShell opened as administrator**
  (`status`, `join`, `models`, `get-model`, `offer`). The Start Menu shortcuts
  work as before.

## [0.1.14] - 2026-12-27

### Changed

- **New AI engine versions.** LUCID moves from a base of v0.3.1 to v0.3.10
  (commit `d0f55b8`), and llama.cpp from b12994 to b13526. Helpers and hubs with
  0.1.13 and 0.1.14 work together, so you do not have to update all computers at
  the same moment.

### Fixed

- **The AI could disappear after a restart.** A model that you downloaded in the
  setup wizard or on **Your computers** worked until TownCompute started again,
  and then the AI stopped. TownCompute now keeps the downloaded file, so the
  model is there after every restart. The file uses disk space next to the AI
  engine's own copy. **If this happened to you:** after the update, open
  **Your computers** and download the model once more.
- **Windows without Microsoft's C++ runtime:** the AI could not start there, and
  every chat said "The AI is busy". The installer now brings these files for the
  AI too. If you see this on 0.1.13 or older, update to 0.1.14.
- **A big model comes back by itself.** When the first look at the graphics card
  failed at start, a model with its own launch settings could stay hidden until
  a restart. The engine now looks again.
- **A model that is too big for one computer** is never offered to LUCID's
  Public Pool. Only the computers in your group can answer for it. TownCompute
  keeps the Public Pool off; this is a second guard.
- **Launch settings always apply.** A model could start without them when the
  engine was busy adding another model at that moment.
- **A model that is approved only for this computer** can no longer be copied by
  other computers in the group when sharing of model files is on. TownCompute
  keeps that sharing off.
- **"Busy" is said when it is busy.** When no helper could take a long question,
  the engine could answer "too large" instead of "busy, try again".
- **A helper that works for another computer says so** and no longer fails the
  load.
- **Going back** to the version before (Windows, **Settings > Updates**) puts the
  database backup in a new database first. If a step fails, your current database
  stays as it is and TownCompute starts again.
- **An admin who has not finished the setup wizard** always lands in the wizard
  after sign-in. In some browsers the Activity page opened instead.
- **Screen readers** now find the main part and a heading on the chat page, and
  the warning in **Staff > Reset password** is read aloud. That warning also
  says what a guest without a backup code must do.

## [0.1.13] - 2026-12-26

### Security

- **Members' and guests' saved chats are locked.** Titles, messages and web
  sources are saved locked with a key only that person holds. Staff cannot read
  them, export them or get them from a backup made after they were locked. While
  the AI answers, the organization's computer reads the question. Staff chats
  are not locked, and the staff chat page says so.

### Added

- **Backup code.** A member gets one code, shown once, and must confirm it is
  saved before the first chat. After a password reset it opens the old chats.
  Without the password and without the code, the old chats are gone forever.
  Staff cannot get them back. The forgot-password page, the reset email and the
  reset page say so too.
- **Settings > Records** shows how many people still have chats that the next
  sign-in will lock, and how many can no longer sign in. For the second group an
  admin can delete those chats. The records log has two new actions for it:
  **Unlocked chats deleted** and **Person started over**.

### Changed

- **Old chats are locked at the first visit after the update.** A member who is
  already signed in enters the password once. Backups made before that still hold
  the old text until they age out.
- **Export records** has the full text of staff chats only. For members and
  guests it has the number of chats and messages, their dates and a line that
  says why there is no text.
- **A new invite or a staff reset no longer deletes locked chats.** The person
  signs in with the new password and opens the old chats with the backup code.
  Whoever made the invite cannot read them. Chats without a lock are still
  deleted, and the records log has both numbers.
- **Guests lose their chats when they sign out**, clear the browser or when the
  sign-in ends after 8 hours. The page warns them before the first chat, at
  sign-out, and when another person signs in on that browser. A guest who gets a
  member invite and opens it in the same browser keeps the chats and gets a
  backup code.
- **The standard privacy notice** describes the lock and the backup code. A
  notice that staff have edited is not changed: check yours.

### Fixed

- **The setup wizard says who really answered the test question.** It always
  said "this organization's computers", also when a backup provider answered. It
  now names the backup provider, or says that a computer in your group answered,
  like the chat page does.
- **"Receipt verified" is said only when it is true.** An answer from a computer
  in your group always said it, also when the receipt was not verified.
- **The Updates page is right directly after an update.** It said that the
  version it had just installed was still available, until the next check. The
  "Update available" menu link now also goes away as soon as a check says "Up to
  date", without a page reload. A page left open during an update on Windows, or
  an update by hand, now shows the new version when TownCompute is back.

## [0.1.12] - 2026-12-25

### Security

- **"Local only" stays on when the database does not answer.** A database error
  counted as "off", so a question could go to a backup provider outside the
  organization's computers. An error now counts as "on".

### Fixed

- **Linux: the first install on a clean computer works.** apt could set up
  TownCompute before PostgreSQL, and the install then stopped with "PostgreSQL
  is not answering". The hub setup now waits for PostgreSQL and finishes in the
  same install.
- **Windows: the uninstall of a helper removes everything.** It stopped halfway,
  because it tried to remove a database service that a helper does not have.
- **Linux: TownCompute works on Debian 12.** The install said OK, but TownCompute
  and LUCID did not start, because they needed newer system libraries than
  Debian 12 has. Both are now built for them (`deps-76a2d48-llama-b12994-2`,
  same LUCID and llama.cpp versions).

## [0.1.11] - 2026-12-22

### Security

- **Password reset links no longer come from the caller.** A reset email now
  uses only a web address the dashboard has used on this hub. Only an admin can
  teach the hub a new address, when an admin makes an invite or signs in; a
  plain staff invite does not. When the caller's address is not known, the hub
  uses its most recent public address (not loopback), then loopback if it has
  no other. If no address is known yet, no email is sent.
- **A staff invite or reset for an existing person deletes their saved chats.**
  Accepting an invite (member or staff) or a staff reset link for an email that
  already belongs to a member, guest or staff member resets the password,
  deletes all of that person's chats and messages, and ends their old sessions.
  The records log shows who made the invite and how many chats and messages
  were deleted.
- **Logs and the support bundle no longer hold chat text.** Web search phrases,
  upstream error text and member questions are no longer written to logs.

### Fixed

- **"Delete chat" now removes the chat for good.** Deleting a chat removes the
  chat and its messages from the database. Usage receipts stay for billing.
  Chats that were deleted before this version are removed too.
- **The chat page warns when HTTPS is off.** On a plain HTTP connection from
  another computer, the page says the connection is not encrypted and asks
  staff to turn on HTTPS.

## [0.1.10] - 2026-12-21

### Fixed

- **A model too big for one computer can now be shared across computers.** In earlier versions, LUCID held back a model that does not fit its computer, and that also kept it out of Slice Quorum. With sharing across computers on, LUCID now plans such a model across helpers and runs it split when enough helpers are online, never on the one computer alone. If the split is not ready, a helper that runs the whole model can answer; if none can, the chat gets a clear reason.
- LUCID is now pinned at fork commit 76a2d48 (deps-76a2d48-llama-b12994).

## [0.1.9] - 2026-12-20

### Fixed

- System status no longer says there is no AI model on a computer without a model of its own when a connected helper serves the model members use.
- Your machines now shows the free space of the disk that holds the AI model folder. It picks the closest matching drive or mount, and shows nothing instead of another disk's number when none matches.
- The Windows build now checks each download's SHA-256 before it goes into the build cache, and downloads a cached file again when its hash is wrong.
- The Linux package now names a real maintainer contact.

## [0.1.8] - 2026-12-20

### Fixed

- **The main hub runs its own MoE model again.** LUCID's startup check used the plain size formula for every model, so a hub with a launch profile for a large MoE model (Qwen4) said the model did not fit and sent its chats to helpers. Startup now uses the same exact check as an approval made while LUCID runs. This affected 0.1.5 to 0.1.7.
- The status script now tells non-root users to run it with sudo instead of saying TownCompute is not configured.
- The allowance page now labels the grace state "Used up, grace period".
- Removed the unused test-only gateway prefix setting from the dashboard end-to-end config.
- Your machines now shows the live free disk space when the AI model folder exists on this computer.
- System status now counts the AI as working when a connected helper in the group serves the model members use.
- The Linux release key README now describes the RSA 4096 signature method, and the Windows build downloads the PostgreSQL zip when it is missing.
- LUCID is now pinned at fork commit e81e313 (deps-e81e313-llama-b12994).

## [0.1.7] - 2026-12-14

### Security

- **Linux updates are checked against a signature.** The Linux package now
  installs the project's public release key. From 0.1.7 on, the in-app update
  on Linux installs a new version only if `SHA256SUMS.txt` carries a valid
  signature (`SHA256SUMS.txt.sig`) from that key. The update to 0.1.7 itself is
  checked by checksum only, as before.

## [0.1.6] - 2026-12-11

Security fixes from the project's own pen test. A hub on 0.1.5 or older should
update. Release page:
<https://github.com/forkcommons/towncompute/releases/tag/v0.1.6>.

### Security

- **CSRF guard no longer lets origin-less cookie requests through.** A
  state-changing request (`POST`, `PUT`, `PATCH`, `DELETE`) that carries the
  `tc_session` cookie must prove its origin with `Origin` or, when that header
  is absent, `Referer`; otherwise it is refused with 403. Requests without the
  session cookie (bearer `tc_` keys, helper and login endpoints) are unchanged.
- **Login costs the same for an unknown email.** The unknown-email branch
  verifies one password against a fixed dummy Argon2 hash, so response timing
  no longer reveals which addresses have accounts.
- **`POST /auth/check-token` no longer echoes its schema.** A missing or
  malformed body gets a plain `400 {"error":"bad request"}` instead of axum's
  serde message with field names.
- **Removing staff handles guest history.** A guest row that only pointed at
  the removed person or the account they used is detached in the same
  transaction. A person who created a guest invite cannot be removed, because
  that invite is kept history; the answer is a plain `409` explaining it,
  instead of a `500`. Database errors are now logged and answered with a
  generic `internal error`, never raw SQL text.

## [0.1.5] - 2026-12-10

Everything from the software: helpers update themselves, the Mac package
includes PostgreSQL, and a computer becomes a hub or a helper from the setup
page. TownCompute now runs LUCID v0.3.1. Release page:
<https://github.com/forkcommons/towncompute/releases/tag/v0.1.5>.

### Added

- **Helpers update themselves.** Each helper asks its hub for the hub's version
  every 15 minutes (a systemd timer on Linux, a LaunchDaemon on macOS, a
  scheduled task on Windows). When the hub is newer, the helper downloads the
  same version from the GitHub release, checks its SHA-256 against
  `SHA256SUMS.txt` (and on Windows the Authenticode signature), installs it and
  stays a helper. A helper never goes past its hub and never goes back. New hub
  routes `/helper/target-version` and `/helper/report` answer only callers on
  the local network, the tailnet or the same computer. **Your machines** shows
  each helper's version. New migration `0036_helper_versions.sql`.
- **Hub or helper from the setup page.** A fresh install can become a helper
  from `/setup`: choose **Helper** and paste the join code. A root-owned trigger
  (systemd path unit, macOS LaunchDaemon, Windows SYSTEM task) does the switch.
  If the join fails, the computer goes back to being a new hub and the page says
  so. The Windows installer also asks for the join code when **Helper** is
  picked.
- **macOS: PostgreSQL included.** The Mac package bundles PostgreSQL 17.6
  (pinned EDB binaries, Apple silicon) and runs a private database on
  `127.0.0.1` (port 5545 or the next free one) under a new LaunchDaemon. A hub
  that already uses its own database keeps it. Homebrew is no longer needed.
- **LUCID v0.3.1.** The engine is the Fork Commons LUCID fork rebased on
  upstream v0.3.1 (commit `737f004`, release `deps-737f004-llama-b12994`), with
  the Windows fixes carried over. TownCompute now stores LUCID's final receipt
  result for each answer, reads the new route and verification headers, asks
  LUCID never to fall back to the public pool, and refuses a non-local LUCID
  address in local-only mode. New migration `0037_lucid_route_verification.sql`.

### Changed

- **Paid backup stops when its spending cannot be read.** Before, a failed
  spending check let the paid provider answer anyway. Now the router skips that
  provider and logs `budget_unknown`. Local AI still answers.

### Fixed

- **Pre-release order.** The hub, the helper agent, the Linux package
  (`0.1.5~rc1`) and the macOS update script now treat `0.1.5-rc2` as newer than
  `0.1.5-rc1`, and `0.1.5` as newer than both.
- **NOTICE** names the LUCID commit and llama.cpp build that ship, with a link
  to their exact source.
- A test that failed from the 11th to the 14th of each month.

## [0.1.4] - 2026-12-10

Linux and macOS hubs can now install an update from the dashboard. Includes the
0.1.3 security fix. Release page:
<https://github.com/forkcommons/towncompute/releases/tag/v0.1.4>.

### Added

- **Install update on Linux and macOS.** Before, **Install update** on Linux
  and macOS only showed a command to run by hand. Now the service writes a small
  request file, and a root-owned trigger (a systemd path unit on Linux, a
  LaunchDaemon on macOS) runs a root script that installs the update and reports
  running, done or failed on the screen. The service never gets root or sudo.
  The root script accepts only a plain file name in the updates folder (never a
  link), copies it to a root-only folder, and checks its SHA-256 against the
  release's `SHA256SUMS.txt`, which it downloads itself. On Linux it also checks
  that the package is `towncompute` and newer than the installed one; on macOS
  it checks the Developer ID Installer signature and Apple notarization.
  Versions 0.1.2 and 0.1.3 still update by hand once (the screen shows the
  command); every later update installs from the screen.

### Fixed

- **Linux: graphics cards for the engine.** The Linux package now adds the
  engine account to the `render` and `video` groups. Without them, Vulkan did
  not see AMD or Intel graphics (found on a Radeon 780M).

## [0.1.3] - 2026-12-10

A security-hardening release. No new features and no changes to how the hub is
installed or run. Release page:
<https://github.com/forkcommons/towncompute/releases/tag/v0.1.3>.

### Fixed

- **CSV export: formula injection guard.** The audit and records CSV export now
  puts a single quote in front of any cell that starts with `=`, `+`, `-`, `@`,
  a tab or a carriage return. This stops a spreadsheet program from running the
  cell as a formula when a staff member opens the file (known as "CSV injection"
  or "formula injection"). Found in the project's first security review.

## [0.1.2] - 2026-12-09

First public release. Release page:
<https://github.com/forkcommons/towncompute/releases/tag/v0.1.2>.

### Added

- **Member chat page**: streamed answers, Markdown, a receipt line under each
  answer ("Answered on ..."), chat history, English and Spanish, a privacy notice
  at first sign-in, and "Report a problem". Members sign in with a one-time
  invite link and a password, or with a guest code.
- **Staff dashboard**: Activity, People, Guest invites, Monthly allowance,
  Backup AI providers, Your machines, System status, Problem reports, Security,
  Staff, Staff activity, Records and Settings, with a short guided tour for new
  staff and a seven-step setup wizard.
- **Allowances and receipts**: a monthly allowance per person with renewal,
  top-up credit, reminder, grace and cutoff (report-only or enforce); usage
  receipts with the four LUCID headers; daily totals and an energy estimate
  (0.525 Wh per 1,000 answer tokens, from a published measurement).
- **LUCID helpers and model sharing**: add other computers as helpers with one
  join code, choose and download models, reuse models already in Ollama or
  LM Studio folders, and set which models may be shared.
- **Engines**: CUDA (Windows, NVIDIA driver with CUDA 13.5 or newer), Vulkan
  (Windows and Linux) and Metal (macOS), picked at install.
- **Web search**: a private SearXNG server bundled with each hub, a plan step
  that decides when to search, and a Sources list under the answer. At most 30
  searches a minute per hub.
- **Local-only mode**: no backup providers and no web search; every chat stays
  on your machines.
- **Backup providers**: Inference Co-op, Ollama, any OpenAI-compatible server
  and Azure OpenAI, tried in the order staff set.
- **Backups and restore**: nightly backup, Back up now, Check this backup, and
  a documented restore.
- **Updates**: Check for updates and Download in the dashboard; on Windows, an
  Install update button (with a pre-update backup) and a Go back button to the
  previous version. Linux and macOS show the command to run.
- **Automatic HTTPS (ACME)**: Let's Encrypt over port 80 (http-01) or Hostinger
  DNS (dns-01), or your own certificate.
- **Two-step sign-in** for staff, lockout, and a staff activity log.
- **Records and retention**: retention setting, export, delete on request, and
  a read-only records log.
- **Installers**: a signed Windows installer, a Debian/Ubuntu package and a
  signed, notarized macOS package, each with a main hub or helper choice.
- **Pilot kit**: a pilot plan, quick-starts for staff and members (English and
  Spanish), a records worksheet and a usability test script.
### Known limits

- A big model split across Windows, Linux and Mac computers together is not
  supported yet. Linux uses its graphics card only through Vulkan, when the
  runtime sees it; split planning runs only on helpers.
- The chat page was tested in a phone-size browser window, not yet on a real
  phone.
- There has been no outside security review yet.
- The Mac package is for Apple silicon only.
- The Linux package is an x86-64 `.deb` only (Ubuntu 24.04 and Debian 12).
- Web search sends short search phrases to public search engines from the hub's
  address. It is off in local-only mode.
- Capacity numbers come from a load test with simulated web search: 72 members
  with a small planner model, the slowest 5% of answers took 47 seconds. The hub
  limit is 30 web searches per minute.
- Not built yet: automatic HTTPS with a DNS provider other than Hostinger, and
  library-card sign-in.
