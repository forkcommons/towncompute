# TownCompute manual

TownCompute is a community AI utility hub that an organization runs for its
members. This manual has three parts.

| Guide | Read it if you... |
| --- | --- |
| [For new users without a technical background](01-new-users-non-technical.md) | run the hub, add members, make keys, set allowances, or answer questions from staff |
| [For technical users and operators](02-new-users-technical.md) | install, configure, back up, upgrade or troubleshoot the parts |
| [Questions and answers](03-faq.md) | want a short answer to a common question |

## Which guide do I need?

- **You will use the staff dashboard, not a terminal.** Start with guide 1. It
  explains every screen and every button in plain words.
- **You will run commands, edit `.env` files or restore a database.** Start with
  guide 2.
- **You are deciding whether TownCompute fits your organization.** Read the
  [README](../../README.md) and the
  [architecture document](../architecture.md).

## Words used in this manual

- **Organization**: the town, library, co-op, nonprofit or other group running
  TownCompute.
- **Member**: a person who uses the chat page. Members do not sign in to the
  staff dashboard.
- **Staff**: a person who signs in to the dashboard. Staff can be an **admin** or
  a **staff** member; admins can change settings and manage staff.
- **Tool key**: an optional secret code that lets one app use a person's
  account. Members sign in with an email and password.
- **Allowance**: the amount of AI spending an account may use in a month.
- **Backup provider**: a paid or other AI service used when LUCID cannot answer.

## Status of this manual

It describes the code in this repository on Dec 3 2026. Some parts of the plan
are not built yet. Where that matters, the manual says "coming" or "not built"
instead of describing a feature as if it works.
