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

## Report a problem

1. Open the **Help** menu and choose **Report a problem**. **Settings** opens on **Privacy**.
2. Type what went wrong.
3. Press **Email support**.

An email to [support@takeaway.theconveniencestore.ai](mailto:support@takeaway.theconveniencestore.ai) opens in your mail app. It holds your words and your Takeaway and macOS versions. Send it from there.

## What leaves your Mac

That depends on how you transcribe and summarise. See [Models and keys](models.md) for how to choose.

- With an on-device model, audio stays on your Mac.
- With your own provider key, Takeaway works with that provider and does not need our servers.
- When you sign in, we run the transcripts and summaries for you. After the meeting, the recording and the names of the people in it go through our servers on Cloudflare to Soniox, which writes the transcript. Soniox deletes the recording and transcript as soon as the transcription is done, usually within minutes. A regular cleanup removes anything left behind, so nothing stays there longer than about two and a half hours. The transcript then goes through OpenRouter to Anthropic's Claude, which writes the summary.

Takeaway's own chat can't see a locked note, not even its title or folder, until you open it with **View note** or unlock it.

Takeaway needs a free account, even with an on-device model or your own key.

Takeaway also connects to a few services whatever you choose.

- It checks our website for updates.
- It reads release notes from GitHub.
- When you download an on-device model, it comes from Hugging Face, which sees your internet address.
- If you connect Google Calendar, it reads your calendar from Google.

## One free trial per Mac

When your free trial starts, Takeaway sends a one-way scrambled code made from your Mac's hardware ID. It never sends or keeps the ID itself, and the code can't be turned back into it. The code is used only to allow one free trial per Mac. It's kept after you delete your account, with nothing linking it to you, so a trial can't be claimed twice. It's deleted two years after your trial starts.

## Deleting a meeting

Deleting a meeting removes it, its recording and its transcript from Takeaway. Copies can remain in your Mac's backups, such as Time Machine, until those expire.
