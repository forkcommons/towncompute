# Questions and answers

Short answers to common questions. For detail, see the
[non-technical guide](01-new-users-non-technical.md) or the
[technical guide](02-new-users-technical.md).

## About the project

**What is TownCompute?**
A community AI utility hub. An organization runs it so its members get a private
chat page, with local machines answering first and paid backups only when
needed.

**Is it only for towns?**
No. A town, library, co-op, nonprofit or any other organization can run it. The
product uses the word "organization" and calls non-staff people "members".

**Is it finished?**
Not fully. Version 0.1.15 is the latest release (0.1.2 was the first public one).
The service, staff dashboard, member chat page, setup wizard, nightly backups
and the installers work. Its [known limits](../../README.md#known-limits)
are listed in the README, and the [pilot kit](../pilot/README.md) lists what is
still coming.

**Is there an installer?**
Yes, for three systems, on the
[v0.1.15 release page](https://github.com/forkcommons/towncompute/releases/tag/v0.1.15):
`TownCompute-Setup-0.1.15.exe` for Windows 10 and 11 (signed by Scott Converse;
it installs PostgreSQL, the service, the dashboard, LUCID and the web search
server), `towncompute_0.1.15_amd64.deb` for Ubuntu 24.04 and Debian 12 (x86-64),
and `TownCompute-0.1.15-arm64.pkg` for Apple silicon Macs (Developer ID signed
and notarized by Apple). `SHA256SUMS.txt` lets you check the download.

**What license is it under?**
The GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later). You may
run, study, change and share it. If you change it and let others use it over a
network, you must offer them your changes.

**Does it work without internet?**
Local LUCID inference does. Backup providers need their own network access, and
so does web search. Local-only mode is built: when it is on, every chat stays on
the machine and backup providers are refused. Web search is off in that mode too. You
still need a model on the computer.

## Accounts and keys

**Do members sign in to the dashboard?**
No. Members use the chat page. They sign in on the same page as staff and land on
the chat page; only staff reach the dashboard.

**Can staff read a member's chats?**
Not the saved ones. They are locked with a key only the member holds. Staff
cannot read them, export them or get them from a backup made after they were
locked. While the AI answers, the computer that answers reads the question: the
main computer, a helper computer, a backup service, or a computer of another
organization whose group yours has joined.
Backups made before the chats were locked still hold the old text until they are
deleted. Staff chats are not locked: the organization can read and export them.
See [Your chats are locked](01-new-users-non-technical.md#your-chats-are-locked).

**What if a member forgets the password?**
A reset link sets a new password. The next sign-in then asks for the backup code
the member saved. With the code, the old chats open. Without the password and
without the code, the old chats are gone forever. No exceptions: staff cannot get
them back, and nobody can. A new invite for the same email works the same way.

**Can I see a member's password?**
No. Passwords are stored as one-way hashes. You can send a reset link instead;
the member chooses a new password.

**What is a tool key?**
An optional `tc_` code that lets one app, such as the VS Code plugin, use a
person's account. It is shown once; TownCompute keeps only a fingerprint of it. A
member who signs in
on the chat page does not need one.

**Can two people share one account?**
No. Each person gets their own account, so usage and allowance stay per person.

**How do I reset a staff password?**
An admin opens Staff, clicks Reset password, and sends the one-time link to the
person. No email is sent automatically.

**Can a removed person be invited again?**
A removed member cannot be invited again. A removed staff member's email address
can be invited again; that makes a new, empty account. A paused person must be
restored first.

**How long does a staff invite last?**
7 days. It works once.

## Allowance and money

**When does the allowance reset?**
On the person's join day each month. If they joined on the 12th, it renews on the
12th. A short month uses its last day.

**Does unused allowance carry over?**
No. Only credit you add with Add credit carries over, and that credit does not
expire.

**What is the difference between report-only and enforce?**
Report-only records what would happen and lets chats through. Enforce blocks
chats after the grace period ends.

**What happens at zero balance?**
Grace starts. When grace ends, the account is cut off in enforce mode, or marked
"would block" in report-only mode.

**How is cost measured?**
The service prices each request from its own `prices` table and saves the figure
with the usage row. The exact figure depends on those prices and on the backup
provider's own billing.

**What does the Inference Co-op cost?**
TownCompute does not set or show the co-op's price. The co-op bills on its own
terms. Ask the co-op for its current rate.

## Chat and providers

**Which provider answers first?**
LUCID, on your own machines. If it cannot answer, the enabled backup providers
are tried in the order shown on the Backup AI services screen.

**Does it search the web?**
Yes, automatically, on a hub that has the bundled search server (the Windows,
Linux and macOS installers add it). When a question needs current facts, such as
opening hours or news, the hub searches first and shows a **Sources** list under
the answer. Members have no switch and searching costs nothing extra. The hub
searches for everyone together at most 30 times a minute; after that, answers
come without search ("No web results; answered without search.").

**Is web search private?**
More private than a public search site, but not secret. The hub's own search
server sends short phrases taken from the question to public search engines, so
they see your hub's internet address, not the member's name. Local-only mode turns web
search off, so nothing is searched then. To run a hub with no web search at all,
an operator keeps a `TOWNCOMPUTE_SEARCH_URL=` line with nothing after it. See the
[technical guide](02-new-users-technical.md#web-search).

**I updated my NVIDIA driver. Why is the engine still Vulkan?**
The engine is chosen when the installer (or `configure.ps1`) runs, not at
restart. After a driver update, run the TownCompute installer again. If the
driver supports CUDA 13.5 or newer and the CUDA engine lists a device, it
switches to CUDA; otherwise it stays on Vulkan. See
[Which engine runs](02-new-users-technical.md#which-engine-runs-cuda-vulkan-or-metal).

**Why do some answers have no sources?**
The hub decides for each question whether a search is needed; math, writing and
general-knowledge questions are not searched. Sources are also missing when the
search finds nothing, when the hub has already made 30 searches that minute, when
the organization keeps no chat history, when local-only mode is on, and for apps
that use a tool key.

**How do I check that web search works?**
Ask the chat page for something current, such as "What is the weather in our
town today?". The answer should list sources. If not, an operator follows
[Check that it works](02-new-users-technical.md#check-that-it-works).

**Why is "Receipt verified" empty?**
Receipt verification appears only when LUCID routes a request to another
machine. A local answer has no receipt to verify.

**Why does an app made for Ollama not work?**
TownCompute accepts the Ollama fields `think`, `keep_alive` and `num_ctx` on its
OpenAI-style address (`/v1/chat/completions`). It does not serve Ollama's own
`/api/chat` address. Point the app at the OpenAI-style one.

**Can I use Ollama, LM Studio or Azure as a backup?**
Yes. Add an Ollama, OpenAI-compatible or Azure OpenAI provider. Save it, then use
Test connection.

**Do I need an API key for every backup?**
The Inference Co-op and Azure OpenAI need one. A local Ollama or most
OpenAI-compatible servers do not.

**When a resident deletes a chat, is it really gone?**
Yes. The chat and its messages are deleted from the database and left out of
records exports. Two things are kept on purpose: the usage receipt (the
organization's billing record) and any nightly database backup taken before
the delete, until that backup is deleted. TownCompute deletes backups older than
your **Keep backups for** setting once a day. It always keeps the newest backup
that can be read, and any newer one, and it does not touch a folder you no
longer use.

## Guests

**Do guest invites work?**
Yes. A staff member makes a code, and the guest redeems it on the sign-in page.
Each staff member can make one invite every 30 days.

**How long does a guest code last?**
The code works for 30 days. It is shown once. After it is redeemed, the guest
gets up to $2.00 (200 credits) for 60 days.

## Operations

**Where are the logs?**
The service logs to standard output. In the dev setup the start script writes
Postgres and LUCID logs to `%LOCALAPPDATA%\towncompute-dev\logs`. The Windows installer writes
logs under `C:\ProgramData\TownCompute\logs`, including the web search log
(only administrators can open that folder);
Linux uses `journalctl`, and macOS uses `/Library/Logs/TownCompute`. See the
technical guide.

**How do I back up?**
Open **Settings → Backups**, choose a folder, and turn on nightly backups. Click
**Back up now** for a copy at once, and **Check this backup** to test one. Keep a
copy of `TOWNCOMPUTE_KEY_ENC_KEY` and the `.env` file separately. See the
technical guide to restore.

**Can I run two dashboard dev servers?**
Vite 8 allows one per folder. Start the second with `--bypass-lock`.

**Is it safe to expose the dashboard to the internet?**
Not without care. The Windows installer listens on port 8090 (443 once HTTPS is
on) unless the operator set another address. Its firewall rules cover private and domain networks, and also networks
Windows marks Public, but there only computers on the same local network can
connect. To reach members beyond your network, turn on HTTPS in the setup wizard
(a real certificate, not the test one) or set the TLS paths, and do not forward
the port to the internet until you have done that. The staff activity log is
always on. Two-step sign-in for staff is built, but it is off unless you turn it
on.

## Still unsure?

- Setting up or repairing: read the [technical guide](02-new-users-technical.md).
- Using the dashboard: read the
  [non-technical guide](01-new-users-non-technical.md).
- How the parts fit together: read the
  [architecture document](../architecture.md).
