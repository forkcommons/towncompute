# Records and retention worksheet

Use this with your clerk, records officer or lawyer. It lists the decisions your
organization must make before and during a TownCompute pilot.

This worksheet is not legal advice. TownCompute does not choose these answers
for you. Where the dashboard has a setting that matches a decision, the
worksheet names it. Where it does not, the worksheet says so plainly, so you can
decide whether the pilot can go ahead.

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

If the hub has web search (the installers add it), it also sends short search
phrases taken from members' questions to public search engines, from the hub's
own internet address, and it opens public web pages. The phrases are not stored
in the database; the answer keeps only the titles, links and short snippets of
its sources. It does not happen in local-only mode, and it does not happen when
chat history is turned off. Decide with your records officer whether that is
acceptable; an operator can turn web search off.

## What the law says (Colorado)

Checked on December 25, 2026. This is a summary to help you start, not legal
advice. Other states have their own rules; your clerk can name yours. No rule
we found names residents' AI chats, so the last column is our reading.

| Question | What the source says | What it means for chats |
| --- | --- | --- |
| Are chats public records? | The Colorado Open Records Act (CORA) covers writings that a government body makes, maintains or keeps for its public work, in any form (C.R.S. 24-72-202). It has exceptions, for example for some personal messages. | City: treat staff chats about city work as public records. The act does not say how a resident's own chats count. Private co-op: the act is written for government bodies, so it generally does not reach one. |
| How long must a city keep them? | CORA sets no time ([state summary](https://content.leg.colorado.gov/sites/default/files/colorado-open-records-act-cora.pdf), 2016). The Colorado Municipal Records Retention Schedule goes by what a record says, not its format. Item 40.100: lasting value, permanent; routine, including routine requests for information, 2 years; extremely short-term value, until read. | There is no entry for AI chats. A quick question may be short-term (until read) or routine (2 years). Ask your clerk which. A staff chat that shaped a city decision is kept as long as the record of that decision. |
| How long must a city library keep them? | Schedule item 70.010.E: records of a patron's use of specific library materials, 3 years. | Ask your clerk whether a chat is such a record. If it is, do not set a shorter time in Decision 2. |
| May a library show a patron's chats to others? | A publicly supported library may not disclose who used it or for what. Exceptions: running the library, the user's written consent, a subpoena, court order or other law, and a custodial parent or legal guardian with access to a minor's card (C.R.S. 24-90-119). | Treat patron chats as private. |
| When must you stop deleting? | The schedule bars destroying a record that matters to a current, pending or expected investigation, audit or legal case. | At once: turn off automatic deletion (Decision 2) and leave **Keep chat history** on. For that person: do not delete their chats, do not send a new invite to their address (accepting it deletes their chats), and do not remove their account. TownCompute has no hold for one person, and a member can still delete their own chats. |

A city may use the state schedule to destroy records only after the Colorado
State Archives approves it for that city. Ask your clerk whether yours is
approved. We read a copy of the schedule revised through October 2022, with some
later pages; the clerk has the current one.

## Decision 1: do we keep chat history?

| Choice | What it means for members |
| --- | --- |
| Keep it | Members see their earlier chats when they return. The text stays in the database. |
| Do not keep it | Chats last only while the browser tab is open. Nothing is written to the history. |

**Setting that matches:** **Settings > Records > Keep chat history**. It is on
by default. Turning it off stops new chats from being stored; when you save, the
screen shows how many existing chats and messages would go and asks you to
confirm. Usage receipts are kept either way.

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

**Setting that matches:** **Settings > Records > Delete chats older than
(days)**. Empty keeps chats until someone deletes them; a number is the
retention period, minimum 1 day. The service checks every hour and deletes old
chats in batches of 500. Saving a rule that would delete chats shows the count
first and asks you to confirm. Each run writes one line in the records log.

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

A records request may ask for a person's chats, usage or account details.

**What the product does today:** an admin opens **People**, finds the person,
and chooses **Actions > Export records**. A reason is required, such as a request
number. The service makes a ZIP with `chats.json` (chats, messages and
timestamps), `usage.csv` (usage receipts), `person.json` (profile without
password data) and `README.txt` (what it is, when, by whom, why). The export is
written in **Settings > Records > Open the records log**. The log cannot be
edited or deleted from the dashboard.

Decide:

- Who may approve a records request: ______________________________
- Who performs the extraction (only admins can export): ______________
- How you will log each request outside TownCompute, if you keep a separate
  register: ______________________________
- How you will tell the person, if the law allows it: ______________________

This part needs your clerk or lawyer. TownCompute gives no legal advice.

## Decision 6: deletion on request

**What TownCompute does today:** a member can delete their own chats from the
chat page. An admin can delete all of a person's chats from **People > Actions >
Delete chat history**, with a required reason and a confirmation that says the
deletion cannot be undone. Usage receipts are kept, and the deletion is written
in the records log. Backups are not changed.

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

- No log of who viewed usage. The records log covers exports and deletions, not
  who opened which screen.
- Chat text still exists in backups until those backups age out (Decision 7).
- The settings and log are in the dashboard; they do not replace your own
  written records policy.
- The privacy notice shown at first sign-in is a template: staff edit it under Settings. Have your records officer or lawyer review it.

If any gap is a blocker, talk to your technical contact before the pilot.

## Sign-off

We have made the decisions above for the pilot period.

Pilot lead: ______________________  Date: __________

Records officer or clerk: ______________________  Date: __________

Senior manager or director: ______________________  Date: __________
