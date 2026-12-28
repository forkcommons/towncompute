# TownCompute pilot kit

This kit is for an organization that wants to try TownCompute with real people
for a set time. It gives you the papers to plan the pilot, teach staff and
members, settle records questions, and watch one person use the product for the
first time.

You do not need to be technical to use most of it. One person should be able to
install TownCompute on a Windows computer (or a Linux or Mac one), or know who will do it for them.

## What is in the kit

Use the documents in this order.

| Order | Document | Who uses it | What it is for |
| --- | --- | --- | --- |
| 1 | [Pilot plan template](pilot-plan-template.md) | The person leading the pilot, with their manager | Fill in the goal, people, dates, success measures, support and stop plan before the pilot starts. |
| 2 | [Staff quick-start](staff-quick-start.md) | Staff who run the hub | One printed page: install, run setup, add a member, read System status, find backups. |
| 3 | [Member quick-start](member-quick-start.md) | Members | One printed page: open the link, set a password, ask a question, get help. Also in [Spanish](member-quick-start.es.md). |
| 4 | [Records worksheet](records-worksheet.md) | The person leading the pilot, with their clerk or lawyer | The decisions about chat history, retention, access, records requests, deletion and backups. |
| 5 | [Usability test script](usability-test-script.md) | One staff member and one non-technical tester | A 45-minute session to watch a first-time person install and use TownCompute. |

## Before you start

- Read the [non-technical manual](../manual/01-new-users-non-technical.md) so
  you know what the product does today.
- Read the [technical manual](../manual/02-new-users-technical.md) if you will
  install it yourself.
- TownCompute 0.1.15 is the latest release. Your technical contact
  downloads the file for your computer from the
  [release page](https://github.com/forkcommons/towncompute/releases/tag/v0.1.15):
  a signed Windows installer, a Linux `.deb` (Ubuntu 24.04 or Debian 12) or a
  signed, notarized macOS `.pkg` (Apple silicon). Read the
  [release notes](../releases/v0.1.15.md), including the known limits.
- Some features are not in the product yet. They are listed at the end of this
  page.

## A note on the records worksheet

The records worksheet is a list of questions, not legal advice. Your
organization decides what to keep, for how long and who may see it. Go through
the worksheet with your clerk, records officer or lawyer. The product does not
choose these answers for you.

## Not in the product yet

Do not promise these during a pilot (see also the
[known limits of 0.1.15](../../README.md#known-limits-in-0115)):

- Automatic HTTPS certificates with a DNS provider other than Hostinger.
  Cloudflare is not supported yet; use the port 80 http-01 challenge or
  Hostinger DNS.
- Library-card sign-in.
- A big model split across Windows, Linux and Mac computers together.

## Related documents

- [Manual index](../manual/README.md)
- [Questions and answers](../manual/03-faq.md)
- [Architecture](../architecture.md)
- [Community AI plan v3](../community-ai-plan-v3.md)

Decide who runs the service and who has a say with the [governance kit](../governance/README.md).
