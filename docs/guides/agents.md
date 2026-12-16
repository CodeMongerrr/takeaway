---
title: Using Takeaway with your AI
order: 60
summary: Let an AI agent read your meetings and suggest edits through the Takeaway command-line tool, the MCP server and the agent skill.
---

## What your AI can use

Takeaway keeps your meetings on your Mac. Three things let an AI agent work with them.

- The **Takeaway CLI** is a command called `takeaway` that an agent runs in a terminal.
- The **MCP server** gives the same meetings to any AI app that supports MCP.
- The agent skill teaches coding agents when and how to use both.

The CLI and MCP server read the library on your Mac. Reading meetings this way needs no internet and no separate sign-in.

## Install the command-line tool

1. Open **Settings** and choose **Developers**.
2. Under **CLI & MCP**, find **Takeaway CLI** and select **Install**.
3. Wait for the message that says `takeaway` is ready to use. If the message asks you to add `~/.local/bin` to your PATH, see [If the terminal can't find `takeaway`](#if-the-terminal-cant-find-takeaway).

The command goes to `~/.local/bin/takeaway`. When Takeaway updates, it moves the command and any installed skill to the new version the next time it opens. To check that it can read your meetings, run these two commands in a terminal.

```bash
takeaway --json doctor
takeaway --json meetings list
```

Open Takeaway at least once first so your meetings exist on the Mac. After that the command works while the app is closed.

### If the terminal can't find `takeaway`

A new Mac doesn't look in `~/.local/bin` for commands, so the terminal may say `command not found`. Add the folder to your PATH, then open a new terminal window.

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zprofile
```

You can also run the command by its full path, `~/.local/bin/takeaway`. The MCP setup and **Connect** below use the full path, so the MCP server works either way.

## Connect the MCP server

1. Install the command-line tool first. **Copy config** works only after that.
2. In **Developers**, next to **MCP server**, select **Copy config**.
3. Paste the configuration into your AI app's MCP settings.
4. Restart the AI app.

The configuration tells the AI app to start the server with `takeaway mcp`, using the full path to the command.

## Connect a coding agent

1. In **Developers**, under **Coding agents**, find your agent.
2. Select **Connect**. Takeaway installs the command-line tool if needed, adds the MCP server to the agent and adds the agent skill.
3. Restart the agent.

The list shows Claude Code, Codex, Cursor and OpenCode. An agent that Takeaway can't find shows **Not found on this Mac**. Once connected, **Reconnect** sets it up again.

## What an agent can do

Ask your AI something like "What did we decide in the last launch meeting?" The agent searches your meetings by title, opens the right one and answers from your notes and summary. It can do the following.

- List and search meetings and folders
- Read notes, summaries, participants and action items
- Read transcripts and earlier meetings in a recurring series
- Export a meeting
- Suggest a replacement for clean notes or a memo
- Import a recording from your Mac while Takeaway is open. Takeaway shows a notice first, and nothing is imported until you select **Import**. Closing the notice declines it.

An agent can't change a meeting without your review, and it can't see locked notes. Locked notes stay hidden from the CLI and the MCP server until you unlock them in the app. See [Lock a note](notes.md#lock-a-note).

An imported recording uses your speech-to-text and summary settings, so its audio can go to the provider you chose. With Takeaway's own transcription, it uses your trial or plan hours. See [Models and keys](models.md) and [Your data and privacy](privacy.md).

## Review suggested edits

A suggested edit does not change the meeting. It waits as a pending edit until you decide.

1. Open the meeting in Takeaway. A banner shows the number of pending edits.
2. Select **Review clean notes** or **Review memo**.
3. Choose **Apply to summary** to replace the clean notes, **Apply to memo** to replace the memo, or **Decline**.

## Verify webhooks

In **Developers**, under **Webhooks**, add a URL to get a POST when a meeting is done (`meeting.completed`) or its notes are written (`note.enhanced`). **Test** sends `webhook.test`.

Each request carries these headers.

- `x-takeaway-event` is the event name.
- `x-takeaway-delivery` is a unique delivery ID.
- `x-takeaway-timestamp` is the send time in Unix seconds.
- `x-takeaway-signature` is `sha256=` followed by a hex HMAC-SHA256.

The signature covers the timestamp, a dot and the raw body, so `{timestamp}.{body}`, keyed with the signing secret Takeaway shows once when you add the webhook. To check a request, compute that HMAC over the exact bytes you received and compare it with the header in constant time. Refuse requests whose timestamp is more than a few minutes old.

Builds before 11 December 2026 signed the body alone. Update a receiver that checks only the body.
