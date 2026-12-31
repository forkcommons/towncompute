# TownCompute for new users without a technical background

This guide is for the people who run TownCompute: library staff, a co-op
coordinator, a nonprofit administrator, a school employee or a local government
employee. You use the staff dashboard in a web browser. You do not need to use a
terminal.

Members do not use the dashboard. They use the chat page on the same web
address. If you are a member, read [Chatting as a member](#chatting-as-a-member)
and [What members see](#what-members-see).

If you will install or repair the parts, read the
[technical guide](02-new-users-technical.md) instead.

## Where to download TownCompute

Version 0.2.0 is the latest release. (0.1.2 was the first public release.)
Whoever sets up your computer downloads one file from the
[release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0).
Which file to pick depends on the computer:

| The computer is... | Download this file |
| --- | --- |
| A Windows 10 or 11 PC (64-bit) | [TownCompute-Setup-0.2.0.exe](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-Setup-0.2.0.exe) |
| A Linux computer running Ubuntu 24.04 or Debian 12 | [towncompute_0.2.0_amd64.deb](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/towncompute_0.2.0_amd64.deb) |
| A Mac with an Apple silicon chip (M1 or newer) | [TownCompute-0.2.0-arm64.pkg](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/TownCompute-0.2.0-arm64.pkg) |

If you are not sure, a Windows PC is the simplest start. There is also a
[SHA256SUMS.txt](https://github.com/forkcommons/towncompute/releases/download/v0.2.0/SHA256SUMS.txt) file on the release page; your technical
helper uses it to check that the download is the real one. The
[release notes](../releases/v0.2.0.md) say what is in this version and what it
cannot do yet.

## What TownCompute does

TownCompute gives your members a private chat page. When a member asks a
question, the hub tries to answer it on machines your organization controls. If
those machines cannot answer, the hub can use a backup AI provider that you
choose.

Three things make it a utility rather than a website:

1. **Each member gets their own account.** You invite a member with a one-time
   link; they choose a name and password. Members never see the dashboard.
2. **Each account has a monthly allowance.** You decide how much AI spending a
   person may use each month. You can add credit on top.
3. **Every chat leaves a record.** The dashboard shows when it happened, which
   machine answered and what it cost. Staff screens do not show the text of a
   member's chats.

You can run TownCompute for a town, a library, a co-op, a nonprofit or any other
organization. Nothing in the product assumes a town.

## The parts you will hear about

You do not operate these directly, but the dashboard refers to them.

| Part | What it is, in plain words |
| --- | --- |
| LUCID | The local AI software. It answers chats on your own machines and can share work with other trusted machines. |
| The router | Part of the TownCompute service. It sends each chat to LUCID first and to a backup provider only when LUCID cannot answer. |
| The service | The TownCompute backend. It stores people, sign-ins, allowances, chats and records. |
| The dashboard | The staff web pages you are reading about. |
| The chat page | The members' web page. It is part of the same TownCompute app as the dashboard. |
| Backup provider | Another AI service the hub may use when LUCID cannot answer. |

## Before you start

You need:

- The web address of your dashboard, given to you by whoever set it up.
- A staff account (email and password).
- Permission to be an **admin** if you will change settings or manage staff.

If nobody has set up the organization yet, the first person to open the
dashboard sees the setup screen.

The first time you sign in, a short guided tour opens on the staff dashboard. It
walks through Activity, People, the monthly allowance, your computers, backup AI
services and System status. Use **Next**, **Back** or **Skip** to move through
it. It does not open by itself again, but you can restart it at any time with
the **Take the tour** link at the bottom of the staff menu.

## Installing on Windows

Download `TownCompute-Setup-0.2.0.exe` from the release page (see
[Where to download](#where-to-download-towncompute)). It is signed by Scott
Converse, so Windows shows the publisher's name. On the computer that will run
the hub, double-click it. Windows asks for permission; allow it. The installer asks whether this computer is the **Main hub** or a
**Helper** (see [Adding another computer](#adding-another-computer)). A main
hub gets everything it needs: the database, the TownCompute service and the
local AI software (LUCID). You do not install anything else, and you do not
need Python or a separate database.

When it finishes, your web browser opens the setup screen at
`http://localhost:8090/setup`. If it does not open, open that address yourself.
The first screen is the one described in the next section. After that, the wizard
helps you choose the address, HTTPS, an AI model, and try a test chat.

If a setup step fails, the installer says so, says TownCompute is not ready to
use, and names the log file with the reason (`TownCompute-configure.log`).

On a computer with an NVIDIA graphics card, the installer uses the faster CUDA
engine only when the card's driver supports CUDA 13.5 or newer. Otherwise it
uses the Vulkan engine, which works on most graphics cards. You do not choose;
the check runs again each time the installer runs. After you update the NVIDIA
driver, run the TownCompute installer again; a restart alone does not switch the
engine.

You can change the AI model later from the dashboard; the models are downloaded
inside TownCompute, not by hand.

The program lives in `C:\Program Files\TownCompute`. Your organization's data,
settings and logs live in `C:\ProgramData\TownCompute`; they stay there if you
uninstall and reinstall. Only administrators of the computer can open that
folder. The Start Menu has **TownCompute** shortcuts to open
the dashboard, start the hub and stop the hub. Starting or stopping the hub
affects everyone using it, so ask the person who looks after the computer.

To remove TownCompute, open **Settings → Apps → Installed apps**, find
**TownCompute** and choose **Uninstall**. It asks whether to also remove your
organization's data. Answer **No** to keep the data for a later reinstall.

## Installing on Linux

Someone technical downloads `towncompute_0.2.0_amd64.deb` from the release page
(Ubuntu 24.04 or Debian 12, x86-64) and installs it on the computer that will
run the hub. It sets up everything the same way the
Windows installer does: the database, the TownCompute service and the local AI
software (LUCID). When it finishes, open `http://<this computer>:8090/setup` in a
web browser and follow the setup screen below. Do the first setup on the main computer itself (`http://localhost:8090/setup`) or from a computer on the same local network. From the internet or over Tailscale it is refused. Your organization's data stays in
place if you remove and reinstall; it is removed only if the package is purged.

## Installing on a Mac

Someone technical downloads `TownCompute-0.2.0-arm64.pkg` from the release page
(Macs with an Apple silicon chip only). Apple has checked and notarized the
package, so the Mac opens it without a warning. The package carries its own
database program (PostgreSQL), so nothing else needs to be installed first.
After the installer finishes, they open
`http://<this computer>:8090/setup` in a web browser to reach the setup screen.
Do the first setup on the main computer itself
(`http://localhost:8090/setup`) or from a computer on the same local network.
From the internet or over Tailscale it is refused.

## Adding another computer

One computer is the main hub: it keeps your organization's information and
shows the dashboard. You can add other computers to give the hub more AI power.
Those are called helpers. A helper does not keep your information and does not
show a dashboard; it only lends its processing power when someone chats.

On the hub's **Your computers** page, choose **Invite a computer**. It makes
one code starting with `tcjoin1.`. Give that whole code to the person setting
up the other computer. They install TownCompute on it and then:

- **Windows:** in the installer, choose **Helper**, paste the code when the
  installer asks for it, and finish the install.
- **Linux or macOS:** after installing, open the setup page in a web browser
  on that computer (`http://localhost:8090/setup`). Choose **Make this
  computer a helper for an existing hub**, paste the code, and choose
  **Make this computer a helper**. The page then says: "This computer is now
  a helper. You can close this page." If it says instead that it lost contact with
  this computer, open **Your computers** on the main hub and check that the
  computer appears there.

Nothing needs to be typed in a terminal. Either way, TownCompute tells the other computer where the hub is,
joins it to the hub, lets the hub use the helper's models, and offers every
model already on the helper. Both computers must be on the same local network.
TownCompute then lists the helper under **Your computers** with the models it
offers. The code lasts 15 minutes and works once.

A helper stays joined for 30 days. If the hub no longer uses it after that, make
a new code and run the join command on the helper again.

When the hub uses HTTPS, the code also names the hub's certificate, so the new
computer can check that it is talking to your hub. A join command may answer:
"Joined, but the hub's certificate is not the one in this join code, so nothing
was sent to it. Make a new code on the hub and join again." Do that: choose
**Invite a computer** again, and run the join command on the helper with the new
code (Windows: `hubctl.ps1 join`; Linux or macOS: `sudo towncompute-join`). The
setup page and the Windows installer do not show this message on screen, so
after adding a helper that way, check that the hub lists it with its models. If
it does not, join it again with a new code and the join command.

### Get a model on a helper

A helper can download its own model; it does not need the hub's dashboard. The
installer brings a list of starter models, and one command downloads the
recommended model from that list, checks the file, saves it and offers it to
your group:

- Windows: `hubctl.ps1 get-model`
- Linux or macOS: `sudo towncompute-get-model`

On Windows, the commands in this section need PowerShell opened with **Run as
administrator**.

To choose another model from the list, add its name, for example
`hubctl.ps1 get-model granite4.2-3b` or
`sudo towncompute-get-model granite4.2-3b`. If the connection stops moving for
two minutes, the download stops with a plain message instead of waiting
forever. If a download fails, nothing half-finished is kept; run the same
command again.

To see the models on the computer and whether each is offered:

- Windows: `hubctl.ps1 models`
- Linux or macOS: `sudo towncompute-models`

To offer the computer's models again (for example a model file copied into the
model folder by hand):

- Windows: `hubctl.ps1 offer`
- Linux or macOS: `sudo towncompute-offer`

A helper offers its models by itself every time its AI engine starts, as long
as the computer has joined the hub. To turn that off, add
`TOWNCOMPUTE_OFFER_MODELS=0` to the settings file `hub.env`; ask the person who
looks after the computer to do that.

To check a computer later, run the status command for its system (the
technical guide lists them). It says whether the computer is a main hub or a
helper, whether its AI engine is ready, and how many computers are connected.
The person who looks after the computers can do this for you.

## First-run setup screen

The setup screen appears only when the organization has no staff account at all.
It creates the first admin and signs them in. **Do this right after the
install:** until that first account exists, anyone on your local network who
opens the page can make it.

| Field | What to enter |
| --- | --- |
| Organization name | The name members will see. For example, "Riverton Public Library" or "Valley AI Co-op". |
| Your name | Your own name, as it should appear in the dashboard. |
| Email | The email you will sign in with. |
| Password | At least 8 characters. |
| Password again | The same password, typed once more. |

This screen works on the main computer itself or from a computer on the same
local network. From the internet or over Tailscale it is refused.

Click **Create my account**. You are signed in as an admin and the setup wizard
opens. New staff join by invite afterwards.

## Setup wizard

After the first admin is made, the setup wizard has six more steps. The dashboard
shows **Finish setting up: N steps left** until you finish. You can stop after any step
and come back: sign in again and you return to the step where you stopped.

| Step | What it asks |
| --- | --- |
| 1. Organization and admin | Already done by the first-run screen. |
| 2. Address | The address members type, like `ai.example.org` or this computer's name. TownCompute suggests this computer's names and network addresses. The port is 443 when HTTPS is on, otherwise 8090. |
| 3. HTTPS | **I already have a certificate**: type the two file paths; TownCompute checks that they load, match each other and cover the address, and shows who issued it and when it expires. **Make a test certificate**: makes one for testing; browsers will show a warning. **Automatic certificate (Let's Encrypt)**: TownCompute gets and renews a trusted certificate for a public address. **Not now**: skip this step for now. Other computers on your network can still open TownCompute, but without encryption: what they type, passwords included, can be read by others on the network. |
| 4. AI model | Pick the model that answers members, or download one that fits this computer. |
| 5. Test chat | Send one real question and see the answer with the line "Answered on: this organization's computers". |
| 6. Members and email | Two optional links: **Add a member** and **Set up email**. |
| 7. Done | A quick-start sheet with the organization name, the address, how to sign in and who to ask for help. Fill in the help contact, then click **Print this sheet** or **Finish setup**. |

While a dashboard page is open over plain HTTP, every staff page says so.
HTTPS keeps what members type private on the way to this computer.

After a change on the HTTPS step, TownCompute says **HTTPS choice saved. A
restart is needed.** Restart the computer that runs TownCompute (the hub);
TownCompute starts again by itself. The new certificate is used from then on.
Staff admins can open the wizard again from **Settings** → **Open the setup wizard
again**.

## Signing in

Everyone signs in on the same page:

1. Open the web address of your organization's TownCompute hub.
2. Enter your email and password.
3. Click **Sign in**.

Staff land on the dashboard. Members and guests land on the chat page. There is
no separate member login.

**If you are a member and have been sent an invite link**, open the link. Choose
your name and a password (typed twice), then click **Create my account**. The
link works once and lasts 7 days.

**If you have a guest code**, click **I have a guest code** on the sign-in page,
type the code and click **Continue**. Enter your name and email, then click
**Start chatting**.

Before your first chat, a page shows your organization's **privacy notice and
terms**. Read it and click **I agree**. It is shown once, and again whenever
staff save a new version. Until you agree, the chat is closed. You can sign out
instead if you do not agree.

If your organization keeps chat history, members then see a **backup code**,
once. Write it down or print it, and keep it in a safe place. **If you forget your
password and do not have this code, your old chats are gone forever. No
exceptions. Staff cannot get them back. Nobody can.** Tick the box to confirm,
then click **Continue**. Guests have no backup code; the page tells them that
their chats live only in that browser and end with the 8-hour sign-in. See
[Your chats are locked](#your-chats-are-locked).

Every member page works in **English and Spanish**. Use the **English / Español**
switch on the sign-in page, the notice page or the chat page. Your choice is
remembered in that browser. If you have not chosen, a Spanish-language browser
starts in Spanish.

Your session lasts 8 hours. Use **Sign out** in the top-right corner when you
finish, especially on a shared computer. If you are a guest, your chats are lost
when you sign out or when the 8 hours end; the page warns you first.

If you forget your password, use **Forgot your password?** on the sign-in page.
When email is set up, a one-time reset link arrives by email and works for one
hour. After a reset, the next sign-in asks for your backup code, because the
new password does not open your old chats. When email is not set up,
an admin opens **People**, opens **Actions** for the member and clicks **Reset
password**, then **Make reset link**, and sends the link. The link is a new
member invite: when the member accepts it, their password changes. Their locked
chats stay: the next sign-in asks for the backup code and opens them. Chats that
are not locked yet are deleted. A paused member must be restored first.
Set up email before the pilot, or decide with staff what to do if someone forgets
a password.

### Two-step sign-in

Two-step sign-in is for staff. It asks for a code from a phone as well as the
password, so a stolen password is not enough on its own.

**To turn it on:**

1. Click **Sign-in security** in the menu.
2. Click **Turn on two-step sign-in**.
3. Install a free authenticator app on your phone, such as Google
   Authenticator, Microsoft Authenticator or Authy.
4. In the app choose **Add account**, then **Enter a setup key**. Type the key
   the screen shows, in groups of four. The screen also has a link that opens
   the app directly on a phone.
5. Type the six-digit code the app shows and click **Turn on two-step sign-in**.
6. The screen now shows **ten recovery codes**. Print them or save them
   somewhere safe, then click **I saved my codes**. These codes are shown once.
   Each one lets you sign in one time if your phone is lost or broken.

**To sign in with it on:** type your email and password as usual. A second
screen then asks for the six-digit code, or one of your recovery codes. You are
not signed in until the code is right.

**If you lose your phone**, use a recovery code. If you have none left, ask an
admin to click **Reset two-step** on the **Staff** screen, then set it up again.

**To turn it off**, open **Sign-in security**, type your password and click
**Turn off two-step sign-in**. An admin can require two-step sign-in for every
staff member on the **Settings** screen; while that is on, staff cannot turn it
off and must set it up before the dashboard opens.

### Locked out?

After five wrong passwords for one account within fifteen minutes, that account
cannot sign in for fifteen minutes. The page says how many minutes are left.
Too many failed tries from one computer also pauses sign-in from that computer
for a while.

- A **password reset link still works** while an account is locked.
- An admin can open **Staff** and click **Unlock** next to a locked person.
- The sign-in page never says whether an email address exists. A wrong email and
  a wrong password get the same words.

## Chatting as a member

![The member chat page: an answer with a Copy button and the line "Answered on: this organization's computers"](../img/chat.png)

The chat page has a **New chat** button and a list of your earlier chats on the
left. On a phone, the list is behind the **Chats** button.

- Type in the box at the bottom. **Enter** sends, **Shift+Enter** starts a new
  line.
- **Stop** stops an answer that is still arriving.
- **Copy reply** copies an answer. **Regenerate** asks the same question again.
- Answers can include headings, lists, tables and code blocks. Code blocks have
  a **Copy** button.
- Under each answer is a line saying where it came from, such as "Answered on:
  this organization's computers". Click that line to see the receipt number and
  the model name.
- If your organization sets a monthly allowance and enforces it, the top bar
  shows how much credit you have left this month. Otherwise no balance is shown,
  because a balance without an allowance would only be confusing.
- If your organization keeps chat history, your chats are listed when you come
  back, and they are saved locked. See
  [Your chats are locked](#your-chats-are-locked). If not, they last only while
  the browser tab is open.
- When a question needs current facts, the hub may search the web first. Under
  the answer you then see "Searched the web for:" and a **Sources** list. See
  [Web search](#web-search).
- **Report a problem** at the bottom of the page opens a small box. Say what
  went wrong, tick "You may contact me about this" if a staff member may get in
  touch, and click **Send**. Staff see it on the Problem reports screen. The
  report carries the page you were on, the TownCompute version and your browser
  name; it does not carry your chat messages. You can send at most ten reports
  in an hour.

The footer of the chat page has a **Privacy and terms** link that shows the
notice again at any time.

If the page says the AI is busy or not reachable, wait a minute and try again.
If it says you are out of credit, ask a staff member.

## Web search

When a question needs current facts, such as opening hours, a news item or a
local event, the hub can look on the web first. This is automatic. Members have
no switch to press, and searching costs nothing extra.

- The hub decides for each question. A question about math, writing or general
  knowledge is answered without a search.
- Under the answer you see "Searched the web for:" and the words it used, and a
  **Sources** list with links you can open. The answer marks its facts with
  numbers such as [1] that match that list.
- If the search finds nothing, or the hub is busy with searches, the page says
  "No web results; answered without search." The answer still arrives.
- The hub runs at most 30 web searches a minute in total, for everyone together.
  After that, answers come without search until the minute is over.
- The hub does the searching itself, with a search server that runs on the hub.
  The searches go out to the internet from your hub's address, as short phrases
  taken from the question. The member's name is not sent. [Local-only mode](#local-only-mode) turns web search off.
- Web search works on the chat page when your organization keeps chat history,
  which is the default today. Apps that use a tool key do not get it.

Web search is only on a hub that has the search server installed (the Windows,
Linux and macOS installers add it). If you never see sources, ask your technical
operator to read the
[Web search part of the technical guide](02-new-users-technical.md#web-search).

## The dashboard screens

![The staff dashboard People screen, showing the sidebar, the "Finish setting up" banner, members, guests and their status](../img/people.png)

The left sidebar lists the screens. Every staff member sees **Activity**,
**People**, **Guest invites**, **Problem reports**, **Sign-in security**,
**Monthly allowance**, **Your computers** (only admins can change it),
**Backup AI services** and **System status**. Admins also see **Staff**, **Staff
activity** and **Settings**. **Open the chat** at the bottom goes to the chat
page. The top bar shows the organization name and your name.

### Activity

The top of the screen shows **Daily totals** for the last 14 days: requests,
spend and who answered; **Details: tokens and energy** adds tokens, estimated
energy, and each source's share. A row is written each day after midnight. The energy figure
is an estimate from published measurements: 0.525 Wh per 1,000 answer tokens
(Husom et al., arXiv 2407.16893), not a meter reading.

Below that is a list of recent chats. It shows the newest 50 across all
accounts.

| Column | Meaning |
| --- | --- |
| Who | The person who chatted. |
| When | When the chat happened. |
| Answered by | Who answered: this computer, another computer here, several computers together, or a backup service. |
| Cost | What the chat cost, in dollars. |

Open **Details: tokens and technical** for the model name, the tokens, how the
request was sent, the trust check, the receipt check and the record number. Most staff never need this. It is
there for audits and troubleshooting.

If the table says "No chats yet", nobody has used the chat page since the hub
started keeping records.

### People

This screen lists everyone who can chat. It is where you add members, pause them
and remove them.

| Column | Meaning |
| --- | --- |
| Name | The person's display name, with their role (Admin, Staff, Member or Guest). |
| Email | The person's email. |
| Status | **Active**, **Paused** or **Removed**. |
| Last used | The last time they signed in or chatted. |
| Actions | **Pause**, **Restore** or **Remove** for a member. Admins also see **Export records** and **Delete chat history**, and **Reset password** for a member. |

**To add a member:**

1. Click **Add a member**.
2. Enter the member's email (and a name if you like).
3. Click **Make invite link**.
4. Click **Copy** and send the link yourself, or click **Email it** when email is
   set up.

The link works once and lasts 7 days. The member chooses a name and a password,
reads the privacy notice and agrees, saves a backup code when chat history is
kept, then lands on the chat page. There is only one way to add someone; the old "Add person" and "Make key" buttons are gone.

If you enter the email of a member who already exists, the screen warns you
before you make the link. When that member accepts the link, their password is
reset and their old sessions end. Locked chats stay, and the member needs the
backup code to open them; whoever made the link cannot read them. Chats that are
not locked yet are deleted, so that a new password never opens them. The action is
written in the records log as **Invite password reset**, with how many chats were
deleted and how many were kept.

Only an admin can invite someone who already has an account. A paused member
must be restored before an invite works. A removed member can be invited again
with the same email address. That makes a new, empty account: the old chats do
not come back. An invite link works only while the person who made it may still make it,
and accepting one closes the other open invites for that email address.

A guest who accepts such a link keeps the guest chats, when they open the link in
the browser they used as a guest. They then have a password and get a backup code.
They stop being a guest: no guest limit and no end date, and their usage history
stays. The same holds for a guest who is invited as staff.

**Waiting to join** appears above the table while any invite is sent but not
accepted yet. It lists the name, email, when the invite was sent, when it
expires, and whether it was emailed.

- **Send again** makes a new link and emails it when email is set up.
- **Copy new link** makes a new link for you to copy and send yourself.
- **Cancel invite** stops the old link from working. You can invite the person
  again later.

A new link or a cancelled invite makes the old link stop working at once. A
person leaves **Waiting to join** when they accept and join the People table.

**To pause a member** (stop them at once, even while they are chatting):

1. Find the member, open **Actions** and click **Pause**.
2. Their next request is refused, and their next sign-in shows "Your account is
   paused." Every record is kept.

**To restore a paused member:** open **Actions** and click **Restore**. They can
chat again immediately.

**To remove a member:**

1. Open **Actions** and click **Remove**.
2. Confirm that you want to remove them.

They can no longer sign in, their tool keys stop working, open invite links to
their address close, and the records log gets a line. Their chats and
usage history are kept. The text of a member's chats stays locked (see
[Records](#records)). An admin can
delete the chats separately under **Actions > Delete chat history**. Removed
people are hidden from the list; tick **Show removed** to see them. Such a row
says **Old account, removed**; an admin also sees the address the account had. You can
invite the same email address again; the person gets a new, empty account.

**Advanced: keys for tools** (admins only) is a collapsed section at the bottom
of the page. Use it only when someone needs a key for a tool such as the VS Code
plugin. The key is shown once. TownCompute keeps only a fingerprint of it, so nobody can
show it again.

### Guest invites

A guest invite is a one-time code you can hand to a visitor. Use it for someone
who needs to try the chat without becoming a member.

| Column | Meaning |
| --- | --- |
| Code starts with | The first characters of the code, so you can tell invites apart. |
| Invited by | The staff member who made the invite. |
| Guest | The guest's name, once they have redeemed the code. |
| Status | **Waiting** (not redeemed yet), **Active until** a date, or **Expired**. |
| Used | How much of the guest's credit has been spent. |

**To make a guest invite:**

1. Click **Make a guest invite**.
2. Copy the full code from the window. It is shown once.
3. Give the code to your guest.

The guest opens the link (or types the code on the sign-in page), enters their
name and email, and goes straight to the chat page. An invite code works for 30
days, and only while the person who made it is still staff. Once redeemed, a guest gets up to $2.00 (200 credits) for 60 days. Each
staff member can make one guest invite every 30 days. A guest can have at most
3 questions being answered at once.

### Monthly allowance

This screen has two parts: the organization settings card at the top, and one row
per account below.

**The settings card** applies to everyone in the organization.

| Setting | What it does |
| --- | --- |
| Monthly allowance per person | The dollar amount each account may spend in a month. Set it to 0 for no limit: with no allowance and no credit, chats are never cut off and the account shows **No limit**. |
| Mode | **Only tell me** records what would happen without blocking anyone. **Stop at the limit** blocks chats when an account runs out. |
| Remind at (% used) | When to record a reminder. The default is 80% of the allowance plus credit. |
| Grace period (days) | How many days an account may keep working after its balance reaches zero. The default is 3. |

Only an admin can change these settings. Other staff see them but cannot edit
them.

A person's allowance resets on the day of the month they joined. If they joined
on the 12th, it renews on the 12th each month. In a short month, it renews on the
last day.

**The account table:**

| Column | Meaning |
| --- | --- |
| Person | The account's email, or name if there is no email. |
| Period | The current allowance period, start to end. |
| Allowance | The monthly allowance for this period. |
| Credit added | Extra credit added on top, which does not expire. |
| Spent | Spending recorded in this period. |
| Left | Allowance plus credit, minus spending. |
| Status | Within allowance, Reminder sent, Grace period, or Cut off. |
| Rules | Enforced or Report only. |
| Add credit | Opens a box to add credit for this person. |

**To add credit:**

1. Click **Add credit** on the person's row.
2. Enter an amount in dollars.
3. Click **Add credit**.

Credit is added on top of the monthly allowance. It is not reset each month.

**What the statuses mean:**

- **Within allowance**: the balance is above zero.
- **Reminder sent**: spending reached the reminder percentage.
- **Grace period**: the balance reached zero, but the grace days have not run out.
- **Cut off**: the grace period ended. In enforce mode, chats are blocked. In
  report-only mode, the hub only records that it would block them.

### Backup AI services

This screen lists the services the hub may use when LUCID cannot answer. The
order matters: the hub tries the first ready provider, then the next.

| Column | Meaning |
| --- | --- |
| Order | The fallback order. Use the arrows to move a provider up or down. |
| Provider | The name you gave it, and its type. |
| Status | Off, Needs key, Test failed, or Ready. |
| Key | "Key saved" with the last four characters, "No key", or "No key needed". |
| Address | The web address of the provider. |
| Buttons | **Edit** and **Remove**. |

**To add the Inference Co-op as a backup:**

1. Click **Add a backup service**.
2. Choose **Inference Co-op** as the type.
3. Keep the name, or change it.
4. Leave the address as `https://gateway.inference.coop/v1` unless the co-op
   tells you otherwise.
5. Choose a model. The choices are `deepseek-flash-green`, `glm-flash-green`,
   `deepseek-flash-tee` and `glm-tee`.
6. Paste the co-op API key.
7. Turn on **Enabled**.
8. Click **Save**.
9. Click **Edit**, then **Test connection**, to check it answers.

**What the co-op costs:** TownCompute does not set or display the co-op's price.
The co-op bills for the usage on its own terms. Ask the co-op for its current
rate and how it bills your organization. The dashboard's cost figures come from
the service's own price list and may lag behind the co-op's invoice.

**To add another provider type:**

- **Ollama**: a local Ollama server or Ollama Cloud. The address for a local
  server is usually `http://127.0.0.1:11434`. A key is optional locally.
- **OpenAI-compatible**: LM Studio, vLLM or llama.cpp. Enter the address and
  model the server offers.
- **Azure OpenAI**: enter the resource address, the deployment name and the API
  version (for example `2024-10-21`). A key is required.

For any provider, save it first, then test it. A test asks the provider for its
model list. A wrong key shows "Could not connect: wrong key".

### Local-only mode

On **Monthly allowance**, the **Settings** card has a **Local-only mode** switch.
Only an admin can change it.

When it is on, chats never leave this machine: the hub never uses a backup
provider, and it refuses any request that is not for the local LUCID model.
Web search is turned off too: the hub makes no search and opens no web page, and
answers come without sources. The
**Backup AI services** screen shows **Off: local-only mode** and you cannot add
a provider. The help text next to the switch says: "Chats never leave this
machine. Backup providers are turned off."

An operator can also pin the mode on with `TOWNCOMPUTE_LOCAL_ONLY=1`. The
switch then appears on but cannot be changed in the dashboard.

### Big models with Strata

LUCID splits a model that does not fit on one graphics card across several
computers. **Strata** is a second engine for very large "mixture of experts"
models: the kind that is mostly unused at any moment. Strata keeps the parts a
conversation uses most on the graphics card, other parts in memory, and the rest
on the disk. In our tests on one ordinary PC it answered much faster than
splitting the same model over the network.

Strata is free software under the MIT license. It is a separate program:
TownCompute does not install it, download models for it, or start it.

**What you need**

- Start Strata yourself on the computer that holds the big model.
- A big model is big. In our tests, the 78 GB model filled a computer with
  32 GB of memory: about 0.2 GB of memory and 0.4 GB of graphics memory were
  left free while it ran. Sizing depends on the model and the machine, so plan
  headroom.
- Keep one big model per computer. While Strata runs a big model, do not ask
  LUCID on the same computer to run big models too: there is not enough memory
  for both.

**Turning it on**

1. Open **Settings**, then **AI engines**.
2. Turn on **Use Strata for big models**.
3. Enter the address Strata shows. It is usually `http://127.0.0.1:18191` on
   the same computer. Only this computer (127.0.0.1 or localhost) or a private
   address on your own network is accepted.
4. If Strata was started with an API key, paste it. It is stored encrypted and
   never shown again.
5. Click **Save Strata settings**, then **Check again**.

**Your computers** shows an **AI engines** card with LUCID and Strata. When
Strata is not running it says so in plain words: "Start Strata on this computer,
then press Check again."

**Big models think before they answer.** Strata needs a thinking budget (512
tokens by default) and leaves extra room for the visible answer on top. The
thinking text is removed: members see only the answer.

**When Strata is busy or slow**

- Strata answers one chat at a time. A few chats may wait for a free slot and
  see "Waiting for a free AI slot...". More than the waiting limit fall back.
- If Strata sends nothing new for the stall timeout (120 seconds by default),
  or is not running, the chat is answered by the organization's LUCID model
  instead. The member sees one plain line: "That took too long; another
  computer is answering."
- In local-only mode, Strata is used only when it runs on this computer
  (127.0.0.1 or localhost).

**A plain paragraph for staff**

> Strata lets this hub answer with one very large AI model on a single computer.
> It is a separate program that someone must start; TownCompute connects to it.
> Because a big model uses almost all of the computer's memory, run one big
> model per computer and keep LUCID from running big models on the same machine
> at the same time. If Strata is busy or stops answering, chats move to the
> organization's usual model and the member is told in one short sentence.

### Staff (admins only)

This screen lists the people who can sign in to the dashboard.

| Column | Meaning |
| --- | --- |
| Name | The staff member's name. "(you)" marks your own row. |
| Email | Their email. |
| Role | Admin or Staff. |
| Two-step | **On** or **Off** for two-step sign-in. A locked account also says **Locked until hh:mm**. |
| Last sign-in | The last time they signed in. |
| Buttons | **Unlock** when the account is locked, **Reset password**, **Reset two-step** when it is on, and **Remove** (not on your own row). |

**To invite a staff member:**

1. Click **Invite staff**.
2. Enter their email.
3. Choose **Staff** or **Admin**. Admins can invite people, reset passwords,
   change settings and manage providers.
4. Click **Make invite link**.
5. Copy the link and send it to them yourself.

No email is sent. The link works once and expires in 7 days. The person opens
it, chooses a name and password, and joins. If you enter the email of someone
who already has an account, the screen warns you before you make the link:
accepting it resets their password. Staff chats, and any chat that is not locked,
are deleted. A member's locked chats stay; the person can still read them on the
chat page with the backup code, but not add to them. A person with two-step
sign-in also enters a code when they accept. A paused person must be restored
before an invite works. An invite that would leave the hub without an admin is
refused.

**To reset a staff password:**

1. Find the person and click **Reset password**.
2. Read the warning: this resets the person's password and deletes their saved
   staff chats and any chat that is not locked. Click **Make reset link**.
3. Copy the one-time link and send it to them.
4. They open the link and choose a new password.

**To remove a staff member:** click **Remove** and confirm. They are signed out
and cannot sign in again. You cannot remove yourself or the last admin.

Their chats and usage receipts are kept, and the records log gets a line with the
number of chats. The rule under **Settings > Records** still deletes old chats.
To export or delete their chats, an admin opens **People**, ticks **Show
removed** and opens **Actions** for that person. Invite links and guest codes
they made and nobody used yet stop working. You can invite the same email
address again; that makes a new, empty account, which does not get the old
chats.

### Staff activity (admins only)

**Staff activity** in the menu shows what staff have done in the dashboard,
newest first. It records sign-ins, wrong passwords, two-step sign-in turned on,
off or reset, lockouts and unlocks, staff invites, removals and password reset
links, members paused, restored or removed, guest invites made, allowance
changes, settings changes (which setting and the old and new value), and backup
service changes. Passwords, API keys and codes are never written in it.

Each page shows 100 rows. Use **Staff member** and **Action** to narrow the
list, and **Download CSV** to save the same rows as a spreadsheet. Rows cannot
be edited or deleted in the app, and the service deletes rows older than one
year automatically.

### Your computers: the computers that run AI here

This screen shows the computers that run AI for your organization, starting
with this one. Every staff member can look. Only an admin can change anything;
plain staff see the same page without the buttons.

- **This computer**: its name, graphics card, free memory and free disk space.
  It also says **Busy** or **Idle** and how many people are waiting.
  **Installer hardware check** repeats the plain advice from when TownCompute
  was installed: whether only small models will run well, whether answers will
  be slow without a graphics card, whether there is room for models, which
  starter models fit, and whether this computer suits being a main hub or a
  helper.
- **Sharing rules**:
  - **Pause sharing now** stops this computer helping anyone until you switch
    it back on. It is the big switch to use when the computer is needed for
    something else.
  - **Pause when this computer is on battery** stops sharing when the power
    cable is out.
  - **Heat limit** is the temperature, in degrees, above which this computer
    stops helping. Leave it blank for no limit.
  - **Serve model files to your group** lets other computers in your group use
    the AI model files on this computer.
  - **Models your group may run here** lists the AI models ready on this
    computer. Tick one to let other computers in your group use it here;
    untick it to stop. Only share a model you are allowed to share.
  - **Outside jobs at once** is set by the AI engine and is shown for
    information.
  - Some changes show **Restart needed**. Close and reopen the AI engine, or
    restart this computer, for those changes to take effect.
- **Computers on your network**: the computers the AI engine found nearby. Each
  one says whether it is **In your group** or **Not in your group**. The AI
  engine does not know their names, so an admin can type a name such as
  “Library desk 2”.
  - **Invite a computer** makes one code (`tcjoin1...`) that the person at the
    other computer pastes into the installer (Windows) or the first setup page
    (Linux and macOS). That joins the
    helper, connects the two computers in both directions, and offers the
    helper's models. The code works for a short time and once. Share it only
    with that person, because anyone who has it can join. A hub that is set to be
    reached only from its own computer makes no code.
  - Each helper listed shows **Offers:** followed by the models the hub can use
    from it.
  - **Join another group** is for joining someone else's group with a code
    they gave you. After you join, questions can also be answered on that
    organization's computers, and they can read them. Local-only mode stops
    this.
- **AI models**:
  - **On this computer** lists the models that are ready. The model members
    use is marked **In use for members**; click **Use for members** next to
    another one to change it for the next question.
  - **Offer to your group** lets other computers use a model you are allowed to
    share. You are asked to confirm. **Stop offering** takes it back.
  - **Found elsewhere** lists models that fit but are not here yet. Click
    **Download** to get one.
  - A model already in an Ollama or LM Studio folder shows under **On this
    computer** as "found in Ollama" or "found in LM Studio". Click **Use from
    Ollama** or **Use from LM Studio** to use that copy without downloading it
    again.
  - **Model folders** lets you add a folder of AI model files already on this
    computer. The AI engine checks the folder and says plainly if it cannot use
    it.
- **Big models across computers**: when turned on, one large model is split
  across several computers so it can run even when it does not fit on one.
  **Parts ready** shows how many parts of each split model are online.
  **Rearrange the model parts** moves the parts onto the best computers. **Plan a split**
  works out how the chosen computers would share the model and how much memory
  it needs. **Run this plan** sends one piece of text across those computers;
  it asks you to confirm first.
- **AI engine**: the program that runs AI models here. It shows whether the
  engine is ready. **Check hardware again** looks at this computer afresh.
  **Install the pinned engine** installs the exact version TownCompute expects.
  **Use the detected engine** uses one that is already on the computer. Both
  ask you to confirm.

If a red box says **The AI service on this computer is not answering**, restart
this computer. If it still does not answer, restart the TownCompute service.
Members cannot chat while it is down.

### System status

The **System status** screen is for every staff member. It answers one
question: is everything working? A big line at the top says **Everything is
working**, **Something needs attention** or **There is a problem**. Below it is
one card for each part of TownCompute, with a coloured dot, a plain sentence
and what to do if something is wrong:

- **Database**: whether the database answers.
- **AI on this computer**: whether the AI service answers, at least one AI
  model is here, and the model members use is here.
- **Email**: set up, or not set up (a warning), or the last email failed.
- **Disk space**: free space on the disks that hold the data and the backups.
  Very little free space is a problem.
- **Backups**: whether a recent backup finished. A backup older than a day and
  a half, or no backup yet, is a warning; a failed backup or missing PostgreSQL
  tools is a problem. The card also says when old backups are not cleaned up,
  and why.
- **HTTPS**: whether members connect over HTTPS, whether the certificate is
  only a test one, and how long it lasts. If the setup wizard saved a new HTTPS
  choice, it says a restart is needed. If HTTPS is off, a link opens the setup
  wizard.
- **Backup AI services**: how many are saved and on. These are not checked live.

The page refreshes by itself every 30 seconds. It also lists the last ten
**Recent alerts**.

When any part is not ok, a thin amber or red bar appears at the top of every
staff page. Click it to open System status. Staff admins also get an email when
a part breaks and another when it is fixed. While a part stays bad, the email
is repeated at most every six hours. If email is not set up, the change is
still listed under Recent alerts.

### Problem reports

Every signed-in person can click **Report a problem**: at the bottom of the
member chat page, and at the foot of the staff sidebar. They write what went
wrong in their own words. The service adds the page, the TownCompute version and
the browser's user agent; it never adds chat messages. One person may send at
most ten reports in an hour.

The **Problem reports** screen lists every report, newest first, with when it
arrived, who sent it, their role, the page, the message and whether they said
staff may contact them. The number of open reports shows beside the link in the
sidebar.

Click **Mark done** on a report you have dealt with. A report disappears from
the open count but stays in the list, marked **Done**.

If email is set up in Settings, staff admins get one email summarizing new
reports. It is sent at most once every 15 minutes, so reports arriving close
together travel in one message. If email is not set up, every report still
appears on this screen.

### Settings (admins only)

**Notice for members** is where you edit the privacy notice and terms every
member and guest accepts. There are two Markdown boxes, English and Español, with
a preview under each. Use the **English / Español** switch on the member pages to
see how each reads. Click **Save the notice** when you are done. Members are
asked to accept the new version at their next sign-in.

The default text is a short plain template. It is not legal advice: have your
organization's lawyer or records officer review this text before you rely on it.
Write in plain words, name the organization rather than a person, and describe
what is stored, who can see it, how long it is kept, that AI answers can be
wrong, what counts as acceptable use, and who to contact.

<a id="records"></a>

**Records** (under **Settings**) holds the organization's chat retention rule
and the records log.
Decide these with your records officer or lawyer; this screen gives settings,
not legal advice. Chat text means the questions and answers. Usage counts and
receipts are separate and are always kept, because they are the
organization's billing records.

| Setting | Meaning |
| --- | --- |
| Keep chat history | On by default. When off, new chats are not stored at all. Turning it off deletes existing chats when you save, after a confirmation. |
| Chat locks | One line says how many people still have chats that are not locked yet. They are locked the next time that person signs in and opens the chat page. |
| Chats nobody will lock | Shown only when there are any: how many people can no longer sign in (removed members, and guests whose access ended) but still have chats without a lock, and how many chats. **Delete these chats** deletes them for good after a confirmation and writes a line in the records log. Check legal holds and open records requests first. TownCompute never deletes them by itself. |
| Delete chats with no new question for (days) | Empty keeps chats until a person deletes them. A number means the service deletes chats with no new question for that many days. Reading a chat does not count. Minimum 1 day. |

The service checks the rule once an hour and deletes old chats in small batches.
Before saving a rule that would delete chats, the screen shows how many chats
and messages would go and asks you to confirm. Usage receipts are kept.

**Open the records log** lists exports, deletions by staff or by the rule above,
and removals of members and staff, newest first: when,
what, whose records, which staff member, the reason, and how many chats. You can
show one kind of action at a time. The log is read-only; there is no delete
button, in the dashboard or in the service.

**Export records** and **Delete chat history** are on the **People** screen,
under **Actions** for a person. Both are for admins and both ask for a reason,
such as a request number. The export makes a ZIP with `chats.json`, `usage.csv` (usage receipts), `person.json` (the profile, without
password data) and `README.txt` (what it is, when, by whom and why). What
`chats.json` has depends on the person:

- **Staff:** every chat and message in full. The staff chat page says "Your
  organization can read and export these chats."
- **Members and guests:** how many chats and messages there are, their dates, and
  a plain line that says why the text is not there.
- **A member who joined the staff:** the older chats stay locked and are listed
  without text; new chats are exported in full.

Deleting
chat history removes the person's chats and messages but keeps usage receipts.
Every export and deletion that staff make is written in the records log.

The **Settings** screen has the organization-wide settings that staff enter.

**Sign-in security** has one switch: **Require two-step sign-in for all staff**.
It is off by default. When it is on, a staff member who has not set up two-step
sign-in is taken to the setup screen right after the password step and reaches
nothing else until it is done. Admins can still reset another person's two-step
sign-in from the **Staff** screen.

**Email** lets the service send invites and password reset links. Fill in:

| Field | Meaning |
| --- | --- |
| Mail server | The address of the outgoing mail server, such as `smtp.example.org`. |
| Port | Usually 587 for STARTTLS or 465 for TLS. |
| Security | STARTTLS, TLS or None. Your mail provider's help page says which. |
| User name | The account name from your mail provider, if it needs one. |
| Password | The mail account password. It is stored encrypted and never shown again. Leave it blank to keep the saved one. |
| From address | The address members see as the sender, such as `ai@example.org`. |
| From name | Optional friendly name, such as your organization's name. |

Click **Save email settings**. Type your own address under **Send a test email**
and click **Send a test email** to check it works.

Until email is set up, everything still works: invite and reset links are shown
on screen so staff can copy them and send them another way. The dashboard says
"Email is not set up. Copy the link and send it yourself."

**Backups** makes a copy of the database every night.

| Field | Meaning |
| --- | --- |
| Backup folder | A folder on this computer where the copies are written, such as `D:\TownCompute backups`. |
| Keep backups for (days) | How many days of copies to keep. Once a day, older copies that this hub made are deleted, also when nightly backups are off or the last backup failed. The newest copy that can be read, and any newer one, are always kept. Files this hub did not make are never deleted. System status says if old copies are not being cleaned up. A backup that stops writing for 10 minutes is stopped and shown as failed. The default is 14. Copies in a folder you no longer use stay until you delete them. |
| Back up every day at | The time of the nightly copy, in this computer's local time. The default is 02:30. |
| Nightly backups | Turn the nightly copy on or off. |

Give each hub its own backup folder: two hubs can share one, but a test hub
made from a copy of the database must use another folder, because it knows the
same file names.

Click **Save backup settings**, then **Back up now** to make a copy at once.
The list below shows each copy, its time, its size and whether it finished.
Click **Check this backup** to restore it into a temporary database, count what
is in it, and throw it away again. The answer is plain, for example "This
backup works: 12 people, 34 chats". Your live database is never touched.

A yellow box on this screen says the copies do not include the secret key
(`TOWNCOMPUTE_KEY_ENC_KEY`). Keep a copy of that key in a safe place. Without
it, a restored system needs the backup-provider keys and the email password
entered again.

**Updates** is at the bottom of Settings. **Check for updates** says whether a
newer TownCompute is published, links to what changed, or says that no releases
are published. **Download** gets the right installer for this computer and
checks it before keeping it (on Windows also the publisher's signature, which is
checked again right before it is installed). **Install update** asks first, then
warns: "TownCompute will stop for about a minute while it updates. Members'
chats in progress will stop." On Windows, and on Linux and macOS from version
0.1.4, TownCompute installs the update itself and the screen
shows how it is going. On Linux and macOS, version 0.1.3 and earlier still show
the one command to run instead: run it once, and every later update installs
from this screen. The daily check switch is on by default and only ever
looks; nothing is downloaded or installed unless you press the button. A small
**Update available** line at the top of the page reminds admins when one exists.
TownCompute works on one download, install or go back at a time; a second
request is told to wait. If a setup step of an update fails, the update status
says so.

Helpers update themselves. From version 0.1.5, each helper checks its hub every
15 minutes and installs the same version the hub runs. There is nothing to press
on a helper. A helper on 0.1.4 or older needs one update by hand first; after
that it follows the hub by itself.

**Go back to version X** (Windows) appears after an update that TownCompute made
from this screen. Before the update installs, TownCompute keeps the previous
installer and takes a database backup. Going back asks you to confirm first,
because the database goes back to that backup: chats and other changes made
since the update are lost. It needs a backup folder: choose one in **Settings**
before you update. The button is normally not offered after the first
update from this screen, because it needs an older installer that TownCompute
downloaded itself. The older version cannot read a database that the newer
version changed, so the backup is restored before the older version starts.
Going back can also drop settings your technical operator added by hand (see
the [technical guide](02-new-users-technical.md)). On
Linux and macOS the screen says going back is only available on Windows for
now.

**Support** is also at the bottom of Settings. **Download support bundle** makes
one file for whoever helps you run TownCompute. It has the version, the AI
engine build, the hardware check, status output, the System status report, the
last 500 log lines and the organization settings with every secret removed.
Passwords, keys, tokens, join codes and members' email addresses are removed;
chats and personal records are never included.

## What members see

Members sign in on the same page as staff, but they land on the chat page, not
this dashboard. A member opens your organization's web address, enters their
email and password, and asks a question. Their name is shown, and they can open
**New chat**, read earlier chats, and sign out.

The member does not choose a model or see a key. The service uses that member's
account and allowance.

- **Invite link:** a one-time link, valid for 7 days. The member chooses a name
  and password, agrees to the privacy notice, saves a backup code when chat
  history is kept, and lands on the chat.
- **Guest code:** a one-time code for a visitor, who enters a name and email,
  agrees to the privacy notice, reads that guest chats live only in that browser,
  and lands on the chat.
- **Your chat page:** the page is part of the same TownCompute app as the
  dashboard. The member does not see the dashboard screens.
- **Where answers run:** under each answer is a line such as "Answered on: this
  organization's computers". Clicking it shows the receipt number and model.
- **Web search:** the hub may search the web for a question that needs current
  facts and show a **Sources** list under the answer. See [Web search](#web-search).
- **History:** if the organization keeps chat history, earlier chats are listed
  when the member returns. History is on by default. An admin can turn it off or
  set how long chats are kept in **Settings > Records** (see [Records](#records)).
- **Help:** members use **Forgot your password?** on the sign-in page, ask a
  staff member, or click **Report a problem** at the bottom of the chat page.
- **Language:** every member page works in English and Spanish. The choice is
  remembered in that browser.
- **Privacy notice:** before the first chat, the member reads the notice and
  clicks **I agree**. Staff edit the text on **Settings**.

Library-card sign-in is planned, not built.

### Your chats are locked

Your saved chats are locked with a key only you hold. Staff cannot read them,
export them or get them from a backup made after they were locked. While the AI
answers, the computer that answers reads your question.

- **Your password opens your chats.** Signing in on another computer or phone is
  enough. If a page asks for your password once more, it needs it to open the
  lock.
- **Your backup code is the spare key.** It is shown once. You need it after a
  password reset. Enter it, and your chats open with the new password from then
  on. If you close or reload the page before you confirm the code, the page
  shows a new code next time. Use the new one.
- **No password and no code means the old chats are gone forever.** No
  exceptions. Staff cannot get them back. Nobody can. Click **I do not have the
  code**, then **Start over**, then **Delete all my old chats forever**. You then
  get a new code, and the old one does not work any more.
- **A new invite for the same email address** sets a new password. Your locked
  chats stay, and you need your backup code to open them. If your account was
  removed, the invite makes a new, empty account and your old chats do not come
  back.
- **Guests have no password and no code.** Their chats open only in the browser
  they joined with. When a guest signs out, clears the browser or the 8-hour
  sign-in ends, those chats are gone forever, unless the guest gets a member
  invite and still has the key in that browser. The key leaves the browser when
  the guest signs out, clears the browser, or saves a backup code and the sign-in
  ends. If another person signs in on that browser while the guest is signed in,
  the page warns first and then deletes the key. If the guest's sign-in has
  already ended, the key stays: it opens nothing without the guest's own sign-in.
- **A guest who gets a member invite** opens it in the same browser, chooses a
  password and gets a backup code. The guest chats stay, and the account is a
  member account with no end date.
- **Staff chats are not locked.** They are work records, and the organization can
  read and export them.
- **Chats from before this feature** are locked the first time you open the chat
  page after the update.
- If the page says **Something does not match**, nothing was sent. Do what the
  page says before you use the chat.

**What the lock does not do:**

- The computer that answers reads each question: the organization's main
  computer, a helper computer, a backup service, or, if your organization has
  joined another group, a computer of that organization. If staff have set up an
  extra AI server (Strata) on another computer, that computer can read it too.
- It does not hide how many chats you have or their dates.
- Database backups made before your chats were locked still hold the old text
  until those backups are deleted under the backup setting.
- The database can hold old text on its disk for a while after the chats are
  locked, until it reuses that space.
- Someone who changes the hub's software, or changes its database on purpose
  while you use it, can capture new chats.
- Someone with a copy of the database can try to guess a weak password. Choose a
  long one.

## Agent access (post-0.2.0 `main`)

Downloadable release **0.2.0** supports agent-friendly installation through
`install-manifest.json`. The next release (already on `main`) adds a new
**Agent access** card under **Settings** (admins only) with three simple
switches:

1. **Allow public AI agents** (on by default) — lets helpful public tools read
   basic hub info (`/llms.txt`, `/api/public/info`, `/api/public/openapi.json`)
   with polite rate limits and no member data.
2. **Allow AI model training crawlers** (off by default) — tells bulk training
   bots not to copy pages (`ai-train=no` in `/robots.txt`).
3. **Allow delegated agent tokens (MCP)** (off by default) — lets you create
   named, expiring, revocable tokens for trusted monitoring tools using
   `/agent/mcp`. Each token is shown **once** when created and can be revoked
   immediately.

**What agent tokens can never touch:** Staff screens, Settings, sign-ins,
member accounts, and private chat history are permanently off-limits to agent
tokens.

## Common questions

**A member says the chat is not working. What do I check?**
Open **People** and confirm the person is listed and **Active**. Then open
**Monthly allowance** and check the person is not "Cut off". Then open
**System status**; if the AI or database card is red, follow the advice there.
If no new chats appear in **Activity**, ask your technical operator.

**Can I see a member's password?**
No. Passwords are stored as one-way hashes. Send a reset link instead; the
member chooses a new password.

**Does the monthly allowance carry over?**
No. The monthly allowance resets each period. Credit you add with **Add credit**
does carry over and does not expire.

**What happens when someone runs out?**
The account enters a grace period. When grace ends, the hub either blocks chats
(enforce mode) or only records that it would have blocked them (report-only
mode).

**Do answers use the web?**
Sometimes. When a question needs current facts, the hub searches the web first
and shows the sources under the answer. It is automatic, free and has no switch.
The search goes out from your hub's address. The hub makes at most 30 searches a
minute for everyone; after that, answers come without search.

**Can a staff member change the allowance?**
Only an admin can change the organization settings. Any staff member can add
credit to one account.

**Do guest invites work?**
Yes. A staff member makes a code, and the guest redeems it on the sign-in page.
Each staff member can make one invite every 30 days. The code works for 30 days.
After redeeming it, the guest gets up to $2.00 (200 credits) for 60 days.

**Is there an installer?**
Yes. Version 0.2.0 has a signed `TownCompute-Setup-0.2.0.exe` for Windows 10 and
11, a `towncompute_0.2.0_amd64.deb` package for Ubuntu and Debian, and a
`TownCompute-0.2.0-arm64.pkg` for Macs with Apple silicon, signed and notarized
by Apple. Each installs the database, the service and LUCID. Download them from
the [release page](https://github.com/forkcommons/towncompute/releases/tag/v0.2.0).

## Glossary

- **Admin**: a staff member who can change settings and manage staff.
- **Allowance**: the AI spending an account may use in a month.
- **Backup provider**: an AI service used when LUCID cannot answer.
- **Credit**: extra money added to one account, on top of the allowance.
- **Cutoff**: the point where an account has no balance and no grace left.
- **Router**: part of the TownCompute service; it sends each chat to LUCID first
  and to a backup provider only when needed.
- **Grace period**: extra days of service after the balance reaches zero.
- **Tool key**: an optional secret code (`tc_`…) that lets one app, such as the
  VS Code plugin, use a person's account. Members sign in with a password and do
  not need one.
- **LUCID**: the local AI software that answers chats on your machines.
- **Strata**: a second AI engine, for very large models. It keeps the most-used
  parts on the graphics card, others in memory and the rest on disk. MIT
  license. TownCompute connects to a Strata you start yourself.
- **Member**: a person who uses the chat page.
- **Receipt**: a record from LUCID saying which machine produced an answer.
- **Report-only mode**: record what would happen, without blocking anyone.
- **Staff**: a person who signs in to the dashboard.
- **Token**: a piece of text. AI services count tokens to measure use and cost.
