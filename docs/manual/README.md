# TownCompute manual

Version 0.2.0 is the latest release. Download it from the
[release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0);
the [release notes](../releases/v0.2.0.md) name each file.

TownCompute is a community AI utility hub that an organization runs for its
members. This manual has two audiences, plus a short question-and-answer page.

## New users: non-technical

You use a web browser and the staff dashboard. You do not need a terminal.

- **Staff:** [TownCompute for new users without a technical background](01-new-users-non-technical.md)
  walks through every dashboard screen: people and invites, guest codes, the
  monthly allowance, backup providers, your machines, system status, problem
  reports and settings. It also covers the seven-step setup wizard and
  [web search](01-new-users-non-technical.md#web-search).
- **Members:** the same guide's [Chatting as a member](01-new-users-non-technical.md#chatting-as-a-member)
  and [What members see](01-new-users-non-technical.md#what-members-see)
  sections explain the chat page: signing in, invite links, guest codes, the
  receipt line, history, English/Spanish, the privacy notice and Report a
  problem.

![The member chat page, with a streamed answer and the "Answered on" receipt line](../img/chat.png)

## New users: technical

You run commands, edit `.env` files, or install and repair the parts.

- **Install and configure:** [TownCompute for technical users and operators](02-new-users-technical.md)
  covers prerequisites, ports, environment variables, the Windows installer,
  the Linux `.deb`, the macOS `.pkg`, the developer setup, web search, the
  engine choice (CUDA, Vulkan or Metal), HTTPS, backups and restore, updates,
  troubleshooting and the security model.
- **Agent-Ready API & MCP:** [docs/AGENT-API.md](../AGENT-API.md) documents
  `install-manifest.json` (`v0.2.0` Level 1), and the post-`0.2.0` `main`
  Level 3 public discovery routes, `Settings -> Agent access`, `/agent/mcp`,
  and `doctor --json`.
- **How the parts fit together:** the [architecture document](../architecture.md)
  has diagrams of the parts, web search and its plan step, the engine choice,
  the data model and request flows. The technical guide has a short
  [Architecture](02-new-users-technical.md#architecture) overview.

![The seven-step setup wizard](../img/wizard.png)

## Questions and answers

[Questions and answers](03-faq.md) gives short answers about the project,
accounts and keys, allowances, chat and providers, guests, and operations.

## Which guide do I need?

| You will... | Start with |
| --- | --- |
| use the staff dashboard, add members, make invites or set allowances | [Non-technical guide](01-new-users-non-technical.md) |
| use the chat page as a member or guest | [Chatting as a member](01-new-users-non-technical.md#chatting-as-a-member) |
| install, configure, back up or troubleshoot the parts | [Technical guide](02-new-users-technical.md) |
| decide whether TownCompute fits your organization | the [README](../../README.md) and [architecture](../architecture.md) |
| plan a trial with real people | the [pilot kit](../pilot/README.md) |

## Words used in this manual

- **Organization**: the town, library, co-op, nonprofit, school or other group
  running TownCompute.
- **Member**: a person who uses the chat page. Members do not sign in to the
  staff dashboard.
- **Staff**: a person who signs in to the dashboard. Staff can be an **admin** or
  a **staff** member; admins can change settings and manage staff.
- **Tool key**: an optional secret code that lets one app use a person's
  account. Members sign in with an email and password.
- **Allowance**: the amount of AI spending an account may use in a month.
- **Backup provider**: a paid or other AI service used when LUCID cannot answer.

## Status of this manual

It describes the code in this repository on Dec 31 2026 (release 0.2.0). Some parts of the plan
are not built yet. Where that matters, the manual says "coming" or "not built"
instead of describing a feature as if it works. The [README](../../README.md)
lists what works today and what is not built.
