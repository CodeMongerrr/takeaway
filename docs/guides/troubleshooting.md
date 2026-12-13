---
title: Troubleshooting
order: 80
summary: Fix missing permissions, a transcript that does not appear, and the update screen, and get help when something goes wrong.
---

## Microphone or system audio is not allowed

Takeaway records your voice and everyone else on the call. It needs **Microphone** and **System audio** access to do that.

1. Open the **Takeaway** menu and choose **Settings**.
2. Open **Permissions**.
3. Find the row with a red name and a warning icon, then press the arrow button on that row.
4. Approve the request from macOS. If macOS has already asked you once, Takeaway opens System Settings so you can turn Takeaway on there.
5. Return to Takeaway. The row shows a check mark.

## No transcript appears

Takeaway needs a transcription provider before it can write a transcript. When none is set, the transcript shows **Transcription failed** and says **Transcription isn't set up yet. Choose a service in Settings.**

1. Press **Open transcription settings**, or open **Settings** and choose **Transcription**.
2. Under **Configure providers**, set up a provider. Some providers ask for an **API key**.
3. Come back to the note and press **Re-transcribe**.

If the **Clean notes** tab shows **Turn on AI notes**, the transcript works but no model is set to write the notes. Press **Choose a plan**, or press **Add API key** to open **Intelligence**. See [Models](models.md) for the choices. On-device models can take a few minutes to warm up before summary text appears.

The transcript area of a note tells you what to do next.

- **Transcription failed**. Press **Re-transcribe**.
- **Audio available**. Press **Re-transcribe** or **Upload transcript**.
- **No transcript available**. Press **Upload audio** or **Upload transcript**.

## Takeaway needs an update

On opening, the app may show **Takeaway needs an update**. This means a later version of Takeaway has already opened your data, and the version you are running cannot read it. Your data is left unchanged.

1. Press **Quit**.
2. Install the latest version of Takeaway from the website.
3. Open Takeaway again.

The same screen has **Copy details** and **Report this on GitHub** if you want to tell us about it.

## An update does not download

If you see **The update download failed**, press **Retry** on that message.

## Report a problem

1. Open the **Help** menu and choose **Report a problem**. The **Privacy** page of Settings opens.
2. Under **Report a problem**, describe what went wrong.
3. Read the box below your words. It shows everything the report holds.
4. Press **Send**. Nothing is sent until you do.

When the report goes through you see **Sent. Thank you.** If your version can't send reports, you see **Email support** in place of **Send**. It opens an email to us with your words and your Takeaway and macOS versions.

If the app closes by itself, the next launch says **Takeaway quit unexpectedly.** Choose **Send** to share a report of the crash, **Don't send** to skip it, or **Always send** to share these reports every time. The report has no meeting content. You can change this later with **Share error reports** on the **Privacy** page. See [Privacy](privacy.md) for what leaves your Mac.

## Get help

Open the **Help** menu and choose **Email support**. The email already holds your Takeaway and macOS versions. You can also write to [support@takeaway.theconveniencestore.ai](mailto:support@takeaway.theconveniencestore.ai) and say which version you use. You find the version under **About Takeaway** in the **Takeaway** menu.

If transcripts or notes stop for everyone, or Takeaway says it's paused, we post status updates on X at [@AayushStack](https://x.com/AayushStack).
