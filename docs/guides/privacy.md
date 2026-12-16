---
title: Your data and privacy
order: 70
summary: Where Takeaway keeps your meetings on your Mac, what it shares, and how to control it.
---

## Where your data lives

Takeaway keeps your notes, transcripts and recordings on your Mac. They sit in one folder, together with your settings and any on-device models you download.

```
~/Library/Application Support/takeaway
```

Open **Settings**, then **General**, to see it. **Data location** shows the path and **Open folder** opens it.

Provider keys you add and your sign-in are kept in the keychain of your Mac.

You choose how long recordings stay. Open **Settings**, then **Meetings**, and set **Audio file retention**. The choices are **Don't save**, **1 day**, **3 days**, **1 week**, **1 month** and **Forever**.

## Usage data and error reports

Both are off until you turn them on.

1. Open **Settings**.
2. Choose **Privacy**.
3. Turn on **Share usage data**, **Share error reports**, or both.

Usage data covers what you do in the app, such as opening it or finishing a recording. It also holds your account ID, your plan and trial end date, your Takeaway and macOS versions, your spoken languages and which speech and AI models you chose. It never holds meeting content. Error reports are cleaned before they are sent. Email addresses, IP addresses, IDs, secrets and the path of your home folder are removed from the report. The error service still sees the internet address the report comes from, as any web service does.

You can turn either switch off again at any time.

## After a crash

If Takeaway quits unexpectedly while **Share error reports** is off, nothing is sent. The next time you open Takeaway, it asks you once what to do with the cleaned report. The report has no meeting content.

- **Send** sends that one report.
- **Don't send** discards it.
- **Always send** sends it and turns on **Share error reports**.

## Report a problem

You can send a report yourself, whatever the switches say.

1. Open the **Help** menu and choose **Report a problem**. **Settings** opens on **Privacy**.
2. Type what went wrong.
3. Read the preview under your text. It shows everything the report holds. That is your words, the Takeaway version and build, your macOS version, your processor type and the recent app log with personal details removed.
4. Press **Send**.

When it goes through, you see **Sent. Thank you.** If your version can't send reports, you see **Email support** in place of **Send** and no preview. It opens an email to [support@takeaway.theconveniencestore.ai](mailto:support@takeaway.theconveniencestore.ai) with your words and your Takeaway and macOS versions. The app log stays on your Mac.

## What leaves your Mac

That depends on how you transcribe and summarise. See [Models and keys](models.md) for how to choose.

Takeaway's own chat can't see a locked note, not even its title or folder, until you unlock it.

- With an on-device model, audio stays on your Mac.
- With your own provider key, Takeaway works with that provider and does not need our servers.
- When you sign in, we run the transcripts and summaries for you. After the meeting, the recording and the names of the people in it go through our servers on Cloudflare to Soniox, which writes the transcript. Soniox deletes the recording and transcript as soon as the transcription is done, usually within minutes. A regular cleanup removes anything left behind, so nothing stays there longer than about two and a half hours. The transcript then goes through OpenRouter to Anthropic's Claude, which writes the summary.

Takeaway needs a free account, even with an on-device model or your own key.

Takeaway also connects to a few services whatever you choose.

- It checks our website for updates.
- It reads release notes from GitHub.
- When you download an on-device model, it comes from Hugging Face, which sees your internet address.
- If you connect Google Calendar, it reads your calendar from Google.
- Usage data goes to PostHog and error reports to Sentry, only when you turn them on or choose to send a report.

## One free trial per Mac

When your free trial starts, Takeaway sends a one-way scrambled code made from your Mac's hardware ID. It never sends or keeps the ID itself, and the code can't be turned back into it. The code is used only to allow one free trial per Mac. It's kept after you delete your account, with nothing linking it to you, so a trial can't be claimed twice. It's deleted two years after your trial starts.

## Deleting a meeting

Deleting a meeting removes it, its recording and its transcript from Takeaway. Copies can remain in your Mac's backups, such as Time Machine, until those expire.
