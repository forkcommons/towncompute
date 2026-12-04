# Records and retention worksheet

Use this with your clerk, records officer or lawyer. It lists the decisions your
organization must make before and during a TownCompute pilot.

This worksheet is not legal advice. TownCompute does not choose these answers
for you. It does not have a screen for most of them yet. Where that is true, the
worksheet says so plainly, so you can decide whether the pilot can go ahead.

Write your answers here, sign it, and keep a copy with the pilot plan.

## What TownCompute stores

On the organization's own computer, in one PostgreSQL database:

- staff accounts: name, email, password hash, role, last sign-in;
- member and guest accounts: name, email, status, last used;
- chat history: the text of questions and answers, per person;
- usage records: who asked, when, tokens, cost, which machine answered, receipt
  fields;
- allowance records and decisions;
- backup-provider settings and email settings (secrets encrypted);
- alerts and health checks.

It does not store payment card data. It does not send chats to TownCompute's
authors. It sends chats to a backup AI provider only when staff have enabled one
and local machines cannot answer.

## Decision 1: do we keep chat history?

| Choice | What it means for members |
| --- | --- |
| Keep it | Members see their earlier chats when they return. The text stays in the database. |
| Do not keep it | Chats last only while the browser tab is open. Nothing is written to the history. |

**Setting that matches:** none in the dashboard today. The database setting
`keep_chat_history` is on by default, and no dashboard screen or supported API
changes it. Turning it off is a database change by a technical operator. A
dashboard setting is planned but not built.

Our choice: keep / do not keep (circle one)

Who approved it: ______________________________  Date: __________

If "do not keep": who will change the setting, and when?

____________________________________________________________________________

## Decision 2: how long do we keep chats?

| Choice | What it means |
| --- | --- |
| Keep until deleted by hand | Chats stay until someone deletes them. This is the current default. |
| Delete after N days | Chats older than N days are removed automatically. |
| Keep only for the pilot, then delete all | A clean end to the pilot. |

**Setting that matches:** none in the dashboard today. The database column
`chat_retention_days` exists, but it is empty (keep all) by default, and no
dashboard screen sets it. Automatic deletion also runs only when that person
next uses the chat page, so old rows can remain until then.

Our choice: ________ days / keep until deleted / delete all at the end

Who approved it: ______________________________  Date: __________

If a number of days: who will set it, and how will you check it worked?

____________________________________________________________________________

## Decision 3: who may see usage?

Usage means counts, cost, model, which machine answered and receipt fields. It
does not include chat text.

**What TownCompute does today:** every staff account can open **Activity** and
see usage for everyone. Admins also see settings. There is no per-person or
per-department limit, and no record of who looked at the screen.

| Choice | What it means |
| --- | --- |
| All staff may see all usage | Simplest. Matches the product today. |
| Only named staff get staff accounts | Limit who is staff. This is the only control the product offers today. |
| Nobody outside the pilot lead | Give a staff account only to the pilot lead. |

**Setting that matches:** the **Staff** screen controls who has a staff account.
Decide the list before the pilot.

Our choice: ______________________________

Names of staff accounts: ______________________________

## Decision 4: who may see the text of chats?

**What TownCompute does today:** no dashboard screen shows the text of a
member's chats. But the text is in the database, in the nightly backups, and on
the computer. Anyone who can open the database or a backup file can read it.
That includes whoever looks after the computer, and anyone with an administrator
account on it.

| Choice | What it means |
| --- | --- |
| Only the technical operator, on request | Written rule: staff do not open the database to read chats. |
| Named people only | List them. |
| Treat as readable by IT staff | Say so in your privacy notice. |

Our choice: ______________________________

How will you tell members? ______________________________

## Decision 5: records requests

A records request may ask for a person's chats, usage or account details. There
is no export button in TownCompute today.

**What the product does today:** a technical operator can read the database or
restore a backup to a temporary database. The **Check this backup** button
already restores a copy and counts people, chats and usage, then deletes the
copy. It does not export a file.

Decide:

- Who may approve a records request: ______________________________
- Who performs the extraction: ______________________________
- How you will log each request (who asked, what was given, when):
  ______________________________
- How you will tell the person, if the law allows it: ______________________

This part needs your clerk or lawyer. TownCompute gives no legal advice.

## Decision 6: deletion on request

**What TownCompute does today:** members cannot delete their own chats from the
chat page. Staff have no screen to delete a person's chats. The service has an
internal delete call, but the dashboard does not use it. Deletion is a database
operation by a technical operator.

Decide:

- Will you accept deletion requests during the pilot? yes / no
- Who approves one: ______________________________
- Who performs it: ______________________________
- Within how many days: ________
- Will you also delete the person's account, or only the chats?
  ______________________________
- What will you tell the person about backups (see Decision 7)?
  ______________________________

## Decision 7: backups

**What TownCompute does today:** a nightly backup copies the whole database,
including chat text, accounts and usage. Defaults: every day at 02:30, keep 14
days. Staff can change the folder, the time and the number of days, and can make
a backup on demand. **Check this backup** tests a copy without touching live
data.

Backups do not include the secret key `TOWNCOMPUTE_KEY_ENC_KEY`. Keep that key
separately; without it, provider keys and the email password must be entered
again after a restore.

Decide:

- Backup folder: ______________________________
- Keep backups for: ________ days (default 14)
- Who may open the backup folder: ______________________________
- If a chat is deleted from the live database, old backups still contain it
  until they age out. Will you delete backup files sooner on request?
  yes / no
- Who may delete a backup file: ______________________________
- Is the backup folder on the same disk as the database? If yes, a disk failure
  loses both. Where is the second copy? ______________________________

## Decision 8: email and guests

**Email:** invite links, password reset links and system alerts can go through
your mail server. The mail password is stored encrypted. Your mail provider can
see the messages. Decide whether to set up email or copy links by hand.

Our choice: set up email / copy links by hand

**Guests:** a guest gets a one-time code, redeems it, and then has up to $2.00
(200 credits) for 60 days. Each staff member can make one guest invite every 30
days. Guest chats are stored like member chats.

- Will you use guest codes during the pilot? yes / no
- Who may make them: ______________________________

## Summary of what the product cannot do yet

These gaps matter for records. Check that your plan works without them:

- No dashboard switch for keeping or deleting chat history.
- No dashboard setting for a retention period.
- No export for records requests.
- No member or staff screen to delete chats.
- No log of who viewed usage.
- The privacy notice shown at first sign-in is a template: staff edit it under Settings. Have your records officer or lawyer review it.
- No two-factor sign-in and no staff audit log.

If any gap is a blocker, talk to your technical contact before the pilot.

## Sign-off

We have made the decisions above for the pilot period.

Pilot lead: ______________________  Date: __________

Records officer or clerk: ______________________  Date: __________

Senior manager or director: ______________________  Date: __________
