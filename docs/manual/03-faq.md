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
No. Steps 1 to 9 of the plan work in a developer setup. Step 10 is in progress.
The local-only install and the installers are not built.

**Is there an installer?**
No. You start the parts by hand today. Installers for Windows, macOS and Linux
are not built.

**What license is it under?**
The GNU Affero General Public License v3.0 or later (AGPL-3.0-or-later). You may
run, study, change and share it. If you change it and let others use it over a
network, you must offer them your changes.

**Does it work without internet?**
Local LUCID inference does. Backup providers need their own network access. A
fully local-only install that refuses overflow is not built yet.

## Accounts and keys

**Do members sign in to the dashboard?**
No. Members use the chat page. Only staff sign in to the dashboard.

**Can I see a member's key?**
No. Keys are encrypted and never shown after they are made. Make a new key to
replace one.

**What happens to the old key when I make a new one?**
It is revoked. The member's next chat uses the new key.

**Can two people share one key?**
No. Each person has one active key, so usage and allowance stay per person.

**How do I reset a staff password?**
An admin opens Staff, clicks Reset password, and sends the one-time link to the
person. No email is sent automatically.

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
LiteLLM reports a cost for each request. The service saves it with the usage row.
The exact figure depends on the pricing configured in LiteLLM.

**What does the Inference Co-op cost?**
TownCompute does not set or show the co-op's price. The co-op bills on its own
terms. Ask the co-op for its current rate.

## Chat and providers

**Which provider answers first?**
LUCID, on your own machines. If it cannot answer, the enabled backup providers
are tried in the order shown on the Backup AI providers screen.

**Why is "Receipt verified" empty?**
Receipt verification appears only when LUCID routes a request to another
machine. A local answer has no receipt to verify.

**Why does a certain app fail against LUCID?**
LUCID rejects some Ollama-only fields (`think`, `keep_alive`, `num_ctx`). Apps
that always send them, such as CivicCast Brief, are not usable today.

**Can I use Ollama, LM Studio or Azure as a backup?**
Yes. Add an Ollama, OpenAI-compatible or Azure OpenAI provider. Save it, then use
Test connection.

**Do I need an API key for every backup?**
The Inference Co-op and Azure OpenAI need one. A local Ollama or most
OpenAI-compatible servers do not.

## Guests

**Do guest invites work?**
You can create and list them, but redeeming a code is not built yet.

**How long does a guest code last?**
7 days by default. The code is shown once.

## Operations

**Where are the logs?**
The gateway writes to `C:\dev\phase-logs\s2gw` in the dev setup. The service logs
to standard output. See the technical guide.

**How do I back up?**
Use `pg_dump` on both the service database and the LiteLLM database, and back up
the `.env` files securely. Test a restore.

**Why does the gateway start script hang when I pipe it?**
Redirect its output to a file instead. LiteLLM's Unicode banner needs UTF-8, and
piping can lose that setup.

**Can I run two dashboard dev servers?**
Vite 8 allows one per folder. Start the second with `--bypass-lock`.

**Is it safe to expose the dashboard to the internet?**
Not as shipped. Everything binds to localhost. Put a TLS reverse proxy in front
and set `TOWNCOMPUTE_COOKIE_SECURE=1` before exposing anything.

## Still unsure?

- Setting up or repairing: read the [technical guide](02-new-users-technical.md).
- Using the dashboard: read the
  [non-technical guide](01-new-users-non-technical.md).
- How the parts fit together: read the
  [architecture document](../architecture.md).
