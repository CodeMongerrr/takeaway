---
title: Recording a meeting
order: 20
summary: Start and stop a recording, get the transcript when the meeting ends, and let your calendar or meeting detection start it for you.
---

## No bot joins the call

Takeaway records your microphone and the sound your Mac plays. That covers your voice and everyone else on the call. Allow the microphone and system audio when asked.

## Ask before you record

Recording laws differ by place. In many places, including several US states and the EU, you need everyone's permission before you record a call. Tell everyone on the call before you start, and stop if anyone says no.

Takeaway helps by posting a short note in the meeting chat when it starts recording. It reads _I'm using Takeaway to record and transcribe this meeting._ It is on unless you turn off **Post recording disclosure in meeting chat** in **Settings**, under **Meetings**. Capturing the meeting chat or shared screens records other people's content too, so the same care applies.

## Start a recording

1. Choose **Start a new meeting** from the Takeaway icon in the menu bar. Takeaway creates a note and starts listening. Or choose **New note**, then press **Record** at the top of the note.
2. To record into a note that is already open, press **Record** at the top of the note. To add more to a finished note, choose **Resume recording** from the note's menu.

You can also set a keyboard shortcut that starts a recording from any app. Open **Settings**, go to **Meetings**, and set **Recording shortcut**.

## Pause and resume a recording

While a recording runs, press **Pause** beside **Stop** at the top of the note. The button changes to **Resume**. Press **Resume** to carry on in the same note.

The recording bar also has a pause button. It shows a play icon while paused and resumes from there.

Takeaway doesn't record while paused. The transcript says **Paused** and **Recording is paused. Resume when you're ready.** When you resume or stop, the note shows a line such as **Recording paused 12:00–12:03 PM** so you can see the gap. The times follow your 12-hour or 24-hour clock setting.

## Stop a recording

Press **Stop** at the top of the note.

With **Stop when meeting ends** turned on, Takeaway can also stop for you. When the call app lets go of the microphone, Takeaway checks again five seconds later. If the call has clearly ended, it stops. This works for recordings you started by hand too, and for calls in your browser, such as Meet.

If Takeaway is unsure, it asks **Did your meeting end?** and says it will stop listening in 30 seconds.

- Press **Stop** to stop now.
- Do nothing and it stops when the countdown ends.
- If the call picks the microphone back up, Takeaway keeps recording.

## Hooks

Takeaway asks before it runs a capture hook from `settings.json` in your Takeaway folder. The prompt says **Run this hook?** and shows the command and when it will run.

Choose **Don't allow**, **Allow once**, or **Always allow**. **Always allow** remembers that command for that trigger. Takeaway keeps that permission in its own data folder, not in your notes folder. App Store builds skip hooks.

## If your Mac sleeps

When your Mac goes to sleep, the recording stops. What was recorded is saved, and Takeaway still writes the transcript and clean notes for it.

When your Mac wakes, a notification says **Recording stopped**. Choose **Resume recording** to carry on in the same note, or **Open note** to see it. The note then shows a line such as **Recording paused 6:42–6:47 PM (Mac was asleep)**, so you can see the gap.

## Record without internet

Once you've signed in, you can record with no internet. Takeaway records as usual.

With Takeaway's own transcription, the note says **Waiting to transcribe. You're offline, so it starts when you're back online.** Takeaway tries again by itself while the app is open. Your Mac keeps the audio until it's transcribed, even with **Don't save** chosen. An on-device model doesn't need the internet at all.

## The transcript arrives when the meeting ends

Takeaway transcribes in short pieces while you record, with who said what, and finishes the rest when you stop. The note opens on **My notes** so you can type your own notes while you talk.

With **Show the recording bar** turned on in **Settings** under **Meetings**, a small bar stays on screen so you can see Takeaway is recording and pause, resume or stop it in one click.

With **Don't save** chosen for recordings, the audio is kept only until it is transcribed, then deleted.

## Calendar events

With **Event notifications** turned on in **Settings** under **Notifications**, Takeaway reminds you two minutes before a calendar event starts. The reminder has a **Join and record** button for events with a meeting link from a known call app, and a **Start recording** button for any other event. **Dismiss** closes it, and it doesn't come back for that meeting. The note takes the event's name.

**Settings** under **Meetings** has three switches for this.

- **Start when meeting begins** is off until you turn it on. Then it starts recording when a calendar meeting with a link begins.
- **Join scheduled meetings** works with the switch above and also opens the meeting link for you.
- **Stop when meeting ends** stops recording when the call ends, in a call app or in Meet in your browser. If Takeaway is unsure, it asks first and stops after 30 seconds. See [Stop a recording](#stop-a-recording).

## Your calendar

The calendar shows only meetings at first. In the calendar sidebar, **Show only meetings** is on. It hides events without a call link or other people, like travel and holidays. Turn it off to see every event.

Takeaway loads your events from about a week back to four months ahead. Move to a later month and it loads that month too.

## Meeting detection

With **Microphone detection** turned on in **Settings** under **Notifications**, Takeaway notices when another app starts using your microphone and asks whether you are in a meeting. Say yes and it starts recording.

**Detection delay** sets how long Takeaway waits before asking. **Exclude apps from detection** lists apps that never trigger the question.

## When the recording ends

Takeaway finishes the transcript and starts a summary. The note shows the summary, **Clean copy** and **Full transcript** next to **My notes**. A summary needs an AI model, which the [models guide](models.md) explains. The [notes guide](notes.md) covers what you can do with each view.

In **Settings** under **Meetings**, **Audio file retention** sets how long the audio stays on your Mac. Choose **Don't save** to keep no audio file. The [privacy guide](privacy.md) has the details.
