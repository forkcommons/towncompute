# TownCompute staff quick-start

Print this page. Keep it near the computer that runs the hub.

## 1. Install (Windows)

1. Get `TownCompute-Setup-0.1.15.exe` from the
   [v0.1.15 release page](https://github.com/forkcommons/towncompute/releases/tag/v0.1.15),
   or from your technical contact. It is signed by Scott Converse. Check its
   SHA256 checksum against `SHA256SUMS.txt` before you run it.
2. Double-click the file. Allow Windows to make changes.
3. Wait while it installs the database, the TownCompute service and the local AI
   software. This can take a few minutes.
4. Your browser opens `http://localhost:8090/setup`. If it does not, open that
   address yourself. The first setup works on this computer or from the same
   local network, not from the internet or over Tailscale.

Program files go in `C:\Program Files\TownCompute`. Your data, settings and logs
go in `C:\ProgramData\TownCompute` and stay there if you uninstall.

## 2. Run the setup wizard

The wizard has seven steps. You can stop after any step and sign in again later.

| Step | What to do |
| --- | --- |
| 1. Organization and admin | Enter the organization name, your name, email and a password (at least 8 characters). Click **Create my account**. |
| 2. Address | Type the address members will use, such as `ai.example.org`. TownCompute suggests this computer's names. |
| 3. HTTPS | **Make a test certificate**: fine for a trial; browsers warn. **I already have a certificate**: enter the two file paths. **Automatic certificate (Let's Encrypt)**: TownCompute gets and renews a trusted certificate for a public address. **Not now**: other computers can still open TownCompute, but without encryption. |
| 4. AI model | Pick a model, or download one that fits this computer. Wait for the download to finish. |
| 5. Test chat | Ask one question. You should see an answer and the line "Answered on: this organization's computers". |
| 6. Members and email | Optional: **Add a member** and **Set up email**. You can do both later. |
| 7. Done | Fill in the help contact, then **Print this sheet** for members. |

After a change on the HTTPS step, restart the computer that runs TownCompute.

**Web search.** A hub made with the installer can search the web for a member's
question when it needs current facts, and shows the sources under the answer.
It is automatic. The hub makes at most 30 searches a minute for everyone; after
that, answers come without search. If members never see sources, tell your
technical contact.

## 3. Add a member

1. Open **People**.
2. Click **Add a member**.
3. Enter the member's email, and a name if you like.
4. Click **Make invite link**.
5. Click **Copy** and send the link yourself, or **Email it** if email is set up.

The link works once and lasts 7 days. The member chooses a name and password,
saves a backup code, then lands on the chat page. Tell members to keep that
code: after a password reset or a new invite, only the code opens their old chats.
Guests have no code: their chats are gone forever when they sign out, clear the
browser, or when their sign-in ends after 8 hours.

To stop someone at once, open **Actions → Pause**. To let them back in, use
**Restore**. **Remove** takes away their sign-in but keeps their chats and usage
records. A removed member can be invited again and gets a new, empty account;
the old chats do not come back. A paused member must be restored before an
invite works.

## 4. Read System status

Open **System status**. The top line is the answer:

- **Everything is working** — nothing to do.
- **Something needs attention** — a warning. Fix it when you can.
- **There is a problem** — fix it now.

Each card has a coloured dot and what to do.

| Card | If it is red or amber |
| --- | --- |
| Database | Restart the hub. If it is still red, call your technical contact. |
| AI on this computer | Restart this computer. If it is still red, restart the TownCompute service. Check **Your computers**. |
| Email | Not set up is only a warning. Check the mail settings, then send a test email. |
| Disk space | Free space or move backups to another disk. Do not delete organization data. |
| Backups | Click **Back up now**. If it fails, check the backup folder, then ask your technical contact about the PostgreSQL tools (`TOWNCOMPUTE_PG_BIN_DIR`). |
| HTTPS | The certificate is a test one or is near expiry. Open the setup wizard and choose a real certificate. Restart afterwards. |
| Backup AI services | These are not checked live. Open **Backup AI services** and use **Test connection**. |

A thin amber or red bar also appears at the top of every staff page. Click it to
open System status. Admins get an email when a part breaks and when it is fixed.

## 5. Backups

Open **Settings → Backups**.

- **Backup folder**: where copies are written, such as `D:\TownCompute backups`.
- **Keep backups for (days)**: default 14.
- **Back up every day at**: default 02:30, this computer's local time.
- **Nightly backups**: on or off.

Click **Save backup settings**. Click **Back up now** to make one at once. Click
**Check this backup** to test a copy. It restores into a temporary database,
counts the people and chats, and throws it away. Your live data is not touched.
Old copies that this hub made are deleted once a day; the newest copy that can
be read, and any newer one, are always kept. Give each hub its own backup folder.

Backups do not include the secret key `TOWNCOMPUTE_KEY_ENC_KEY`. Keep a copy of
that key somewhere safe. Without it, a restored system needs the backup-provider
keys and the email password entered again.

## Who to ask for help

Name: ______________________________

Phone or email: ______________________________

Hours: ______________________________
