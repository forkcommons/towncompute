# Usability test script (45 minutes)

One non-technical person uses TownCompute for the first time. One staff member
watches, takes notes and asks questions. The point is to find where the product
or the quick-start sheets confuse people, not to prove that they work.

Run this before the pilot starts, and again if you change the setup wizard, the
quick-start sheets or the member page. Two or three testers are enough for a
pilot.

## Before the session

- [ ] A computer with TownCompute not yet installed, or a fresh test
      installation. Do not use the live pilot data.
- [ ] The installer file and its SHA256 checksum.
- [ ] A printed [staff quick-start](staff-quick-start.md) and
      [member quick-start](member-quick-start.md).
- [ ] A test email address the tester can open.
- [ ] A phone timer.
- [ ] Consent: explain that you are testing the product, not the person. Ask
      permission to take notes, and to record audio or screen if you plan to.
      Say they can stop at any time.
- [ ] Agree what "done" means for each task, and that you will not help unless
      they are stuck for more than two minutes.

## Roles

- **Tester:** the non-technical person. They do the work.
- **Observer:** reads the script, keeps time, takes notes, does not take over.
- **Helper (optional):** only fixes a broken machine or a failed download.

## What to say at the start (2 minutes)

> "Thank you for helping. We are testing TownCompute and its printed guides, not
> you. There are no wrong answers. Please think aloud: say what you are looking
> for and what you expect. I will take notes and will not interrupt unless you
> are stuck for a while. You can stop at any time."

Ask: "Have you used a chat app before? Have you ever installed software on
Windows?" Note the answer.

## Tasks

Keep to the times. If a task runs over, stop it and move on. Write what happened.

| Time | Task | Say this | Watch for |
| --- | --- | --- | --- |
| 0–5 min | Install | "Please install TownCompute using this file and the checksum." | Do they find the file? Do they understand the checksum? What do they do with the Windows warning? |
| 5–15 min | Setup wizard | "Set up the organization and get to the end of the wizard. On the HTTPS step, choose **Make a test certificate**. Pick the model already on the computer." | Where do they hesitate? Do they understand address, HTTPS and model? Do they know what "test certificate" means? |
| 15–22 min | Add a member | "Add a member called Alex with this email, and get the invite link ready to send." | Do they find **People**? Do they understand "Make invite link" vs "Email it"? |
| 22–32 min | Member chat | "Now pretend you are Alex. Open the invite link in a private window, set a password, and ask the AI one question about your organization." | Do they find the link? Is the password rule clear? Do they read the notice? Do they save the backup code, and do they understand what happens if they lose it? Can they send and read the answer? |
| 32–37 min | Receipt and status | "Find out where that answer came from. Then find out whether everything is working." | Can they find and understand the receipt line? Do they read System status correctly? |
| 37–42 min | Help and stop | "Use this sheet to find what to do if you are out of credit." / "Show me where the backups are." | Do they use the quick-start sheet? Do they know who to ask? |
| 42–45 min | Debrief | Questions below. | Their words, not yours. |

If the installer is not available, start at the setup wizard on a prepared test
machine and note that install was not tested.

## What to note for each task

Write one line per task:

- Completed alone / completed with help / did not complete.
- Time taken.
- Where they looked first.
- The exact words they said when confused.
- Anything they read aloud from the screen or the sheet.
- Any error message, and whether they understood it.

Do not write "user was confused". Write what they did: "Clicked Staff, then
Settings, then asked where members are."

## Questions after (3 minutes)

Ask these in order. Let silence do the work.

1. In your own words, what does TownCompute do?
2. What was the easiest part?
3. What was the hardest part?
4. When you saw the line under the answer, what did you think it meant?
5. Did you feel sure your question stayed on your organization's computer? Why
   or why not?
6. Was there anything you were afraid to type? What?
7. Did the printed sheet help? Which part did you use?
8. If a friend asked you to show them how to use it, what would you tell them?
9. What one thing should we fix first?

## After the session (10 minutes, observer only)

1. Score each task: pass, pass with help, fail.
2. List the three biggest problems in the tester's words.
3. For each, say whether it is a product problem, a quick-start sheet problem,
   or a training problem.
4. Change one thing before the next session. Note the change.
5. Keep the notes with the pilot records. Do not put the tester's real name in
   shared notes unless they agreed.

## Short report template

| Task | Result | Time | Main problem | Fix |
| --- | --- | --- | --- | --- |
| Install | | | | |
| Setup wizard | | | | |
| Add a member | | | | |
| Member chat | | | | |
| Receipt and status | | | | |
| Help and stop | | | | |

Tester experience (one line): ______________________________

Tester comfort with computers (1–5): ____

Observer: ______________________  Date: __________
