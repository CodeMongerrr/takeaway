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

Takeaway needs a transcription provider before it can write a transcript. When none is set, the transcript shows **Couldn't transcribe this meeting** and says **Transcription isn't set up yet. Choose a service in Settings.**

1. Press **Open transcription settings**, or open **Settings** and choose **Transcription**.
2. Under **Configure providers**, set up a provider. Some providers ask for an **API key**.
3. Come back to the note and press **Retry**.

Takeaway tries a failed transcription again by itself while the app is open. If it stops trying, the transcript shows **Couldn't transcribe this meeting**, says why, and shows **Retry**. Press **Retry** to try again. A failed upload or re-transcribe isn't tried again by itself, so press **Retry** there too. Your own notes stay as they are.

If you see **You've used everything your plan includes. Choose a plan to keep going.**, your hosted hours for the month are used up. Press **Choose a plan** to move up a plan, or wait for next month's hours. If hosted is busy for everyone you may see **Hosted is busy today. Your notes still work on this Mac. We'll be back tomorrow.** That is a pause on our side, not a limit on your hours. Press **Use on-device** to keep going on this Mac, or try again tomorrow. See [When your trial or hours run out](account.md#when-your-trial-or-hours-run-out).

If the **Clean notes** tab shows **Turn on AI notes**, the transcript works but no model is set to write the notes. Press **Choose a plan**, or press **Add API key** to open **Intelligence**. See [Models](models.md) for the choices. On-device models can take a few minutes to warm up before summary text appears.

The transcript area of a note tells you what to do next.

- **Couldn't transcribe this meeting**. Press **Retry**. If it says the provider isn't set up, press **Open transcription settings**.
- **Audio available**. Press **Re-transcribe** or **Upload transcript**.
- **No transcript available**. Press **Upload audio** or **Upload transcript**.

## A note says it's waiting to transcribe

**Waiting to transcribe. You're offline, so it starts when you're back online.** means the recording is safe on your Mac. Takeaway transcribes it by itself once you're online again, while the app is open. See [Record without internet](recording.md#record-without-internet).

If it says **Waiting to transcribe. Sign in to start.**, sign in and it starts.

## The recording stopped when my Mac slept

A Mac that goes to sleep stops the recording. What was recorded is saved. When the Mac wakes, choose **Resume recording** in the notification to carry on in the same note. See [If your Mac sleeps](recording.md#if-your-mac-sleeps).

## Takeaway needs an update

On opening, the app may show **Takeaway needs an update**. This means a later version of Takeaway has already opened your data, and the version you are running cannot read it. Your data is left unchanged.

1. Press **Quit**.
2. Install the latest version of Takeaway from the website.
3. Open Takeaway again.

The same screen has **Copy details** and **Report this on GitHub** if you want to tell us about it.

## An update does not download

If you see **The update download failed**, press **Retry** on that message.

## Report a problem

1. Open the **Help** menu and choose **Report a problem**. **Settings** opens on **Privacy**, with the form under **Report a problem**.
2. Describe what went wrong if you like. A message is optional.
3. Tick **Include recent logs** if you want to send them. Select **Preview logs** to read them first. That ticks the box for you, so untick it if you change your mind. Logs stay off until you tick the box or open the preview.
4. Select **Send report**.

A report is linked to your account so we can reply. We delete it after 30 days and when you delete your account. If you're not signed in or can't send it, select **Email support** on the same form. It opens a message with your words and your Takeaway and macOS versions. Logs are not included. See [Privacy](privacy.md) for what leaves your Mac.

## Get help

Open the **Help** menu and choose **Email support**. The email already holds your Takeaway and macOS versions. You can also write to [support@takeaway.theconveniencestore.ai](mailto:support@takeaway.theconveniencestore.ai) and say which version you use. You find the version under **About Takeaway** in the **Takeaway** menu.

If transcripts or notes stop for everyone, or Takeaway says it's paused, we post status updates on X at [@AayushStack](https://x.com/AayushStack).
