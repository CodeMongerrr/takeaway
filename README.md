<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/mark-dark.svg">
    <img src=".github/assets/mark-light.svg" width="96" height="96" alt="Takeaway mark, a ring and dot">
  </picture>
</p>

<h1 align="center">Takeaway</h1>

<p align="center">
  <strong>Meeting notes for your Mac. No bot joins the call, and the whole app's code is here.</strong>
</p>

<p align="center">
  <a href="https://theconveniencestore.ai/takeaway?ref=github"><strong>Download for Mac</strong></a> ·
  <a href="https://theconveniencestore.ai/docs/takeaway">Docs</a> ·
  <a href="https://theconveniencestore.ai/takeaway#plans">Plans</a> ·
  <a href="mailto:support@takeaway.theconveniencestore.ai">Support</a>
</p>

<p align="center">
  <a href="https://theconveniencestore.ai/takeaway?ref=github">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/assets/hero-dark.webp">
      <img src=".github/assets/hero-light.webp" width="900" alt="A meeting open on the Clean notes tab, with topics, decisions and next steps, shown with sample data">
    </picture>
  </a>
</p>

Takeaway listens to your mic and to the sound your Mac plays. Nobody joins the call. When the meeting ends you get the full transcript, a clean copy without the ums and ahs, and short notes. All of it is saved on your Mac.

## What you get

### Record without a bot

- **Start in one click.** Press Record in a note, start from the menu bar, or use a shortcut from any app.
- **Join and record.** A reminder appears two minutes before a calendar event, with Join and record in one click.
- **Your voice and the call, kept apart.** Your mic and the call's sound are separate, so the transcript knows who spoke.
- **A small recording bar.** Pause, resume or stop without leaving the call.
- **Pause and resume.** The note marks the gap.
- **It notices meetings.** When another app starts using your mic, Takeaway asks if you are in a meeting. It can stop when the call ends.
- **Bring your own audio.** Drop an audio file into a note to transcribe it.
- **Dictation anywhere.** Turn it on in Settings, press your shortcut and your words land where the cursor is.

### Read it your way

- **Clean notes.** A short write-up of topics, decisions and next steps. Pick a template or make your own.
- **Clean copy.** The transcript without filler words, one paragraph per speaker, made on your Mac.
- **Full transcript.** Speakers are labelled. Rename one and change several turns at once.
- **My notes.** Your own words, next to everything else.
- **Retry.** If a meeting could not be transcribed, retry it in one click.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/chat-dark.webp">
    <img src=".github/assets/chat-light.webp" width="900" alt="Ask anything open on a meeting, with an answer and the transcript lines it came from, shown with sample data">
  </picture>
</p>

### Ask anything

- **Chat with one meeting or all of them.** Ask for a follow-up email, the key decisions or a shorter summary.
- **See where an answer came from.** When it quotes the meeting, Sources shows the lines, the speaker and the time.
- **You stay in charge.** An edit it suggests waits until you press Apply to summary.
- **Search.** Press ⌘K to find words in any note or transcript.

### Stay on top of it

- **Action items.** One list of follow-ups from all your meetings. Edit one, mark it done, set who it is for and jump back to the note.
- **Folders.** Group meetings by client or project, with context and files for each folder.
- **Calendar.** Connect Apple Calendar or Google Calendar and each note starts with the right title.
- **Locked notes.** Open a locked note with Touch ID or your Mac password. Agents and search never see it.
- **Export.** PDF, TXT, Markdown or Org.
- **Version history.** Every note keeps earlier versions you can restore.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/action-items-dark.webp">
    <img src=".github/assets/action-items-light.webp" width="900" alt="The Action items page with open and done follow-ups from several meetings, shown with sample data">
  </picture>
</p>

### Make it yours

- **Choose how it transcribes.** An on-device model, your own provider key, or a hosted plan.
- **60 languages on the hosted plan.** You don't have to pick one first.
- **Clear settings.** An i button explains the options that need it. Light, dark or follow your Mac.
- **Dictionary.** Teach it names and terms so they come out right.
- **Report a problem from Settings.** You see the logs before you send them.
- **Share error reports and usage data only if you want to.** Both are off until you turn them on.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/settings-dark.webp">
    <img src=".github/assets/settings-light.webp" width="900" alt="Settings open on Developers, with the command-line tool installed and the coding agents connected, shown with sample data">
  </picture>
</p>

## Download

**[Download Takeaway for Mac](https://theconveniencestore.ai/takeaway?ref=github)**

macOS 15 or later on Apple silicon. Signed and notarised by Apple. The app needs a free Takeaway account, and a free trial comes with it. Plans are Light, Medium, Heavy and Teams, with monthly hours. See the [Takeaway page](https://theconveniencestore.ai/takeaway#plans).

Download Takeaway only from theconveniencestore.ai/takeaway.

## Your data

- **Your library stays on your Mac.** Notes, transcripts, clean copies and recordings live in a local folder.
- **Keys stay in the Keychain.** Your provider keys and your sign-in are kept there.
- **On a hosted plan,** your audio passes through our server without being stored. The speech provider deletes it once it is transcribed. Your notes are written by AI providers set to zero data retention, so they don't store your words or train on them.
- **Reports are yours to send.** Error reports and usage data are off until you turn them on. A problem report you send yourself is deleted after 30 days.

Read [Your data and privacy](docs/guides/privacy.md) for the full story.

## Use it with your AI agents

Takeaway ships a command-line tool and an MCP server, so an agent can search and read your meetings. One click on Coding agents in the sidebar connects Claude Code, Codex, Cursor or OpenCode. Edits an agent suggests wait for your approval, and locked notes stay hidden.

```bash
takeaway meetings list
takeaway mcp
```

Read [Using Takeaway with your AI](docs/guides/agents.md).

## Build from source

A build you make yourself runs on your own keys or on-device models. It doesn't need an account, so skip the sign-in step.

| | Downloaded app | In a build from source |
| --- | --- | --- |
| Account | Free Takeaway account | Not needed, skip sign-in |
| Transcription and notes | Hosted plan, your own key, or on-device | Your own key or on-device |
| Calendars | Apple and Google | Apple |
| Updates | Automatic and signed | You rebuild |

You need Xcode 26 or later with its Metal toolchain, and Rust through [rustup](https://rustup.rs). The repo pins the Rust version.

```bash
xcodebuild -downloadComponent MetalToolchain
cd apps/desktop-gpui && cargo run --locked
```

The first build takes a while. If the folder path has a space in it, set `CARGO_TARGET_DIR` to a folder without one. The [Mac app README](apps/desktop-gpui/README.md) covers profiles, tests and packaging.

| Path | What it is |
| --- | --- |
| `apps/desktop-gpui/` | The Mac app, in Rust on GPUI |
| `apps/takeaway-api/` | The API behind the hosted plan, on Cloudflare Workers |
| `apps/cli/` | The command-line tool and MCP server |
| `crates/` | Shared Rust code for audio capture, transcription, storage and export |
| `skills/takeaway/` | The skill an AI agent loads to work with your meetings |
| `tools/meeting-capture/` | The Swift helper that records a call's audio |

## Docs, support and status

- **Docs.** Guides live at [theconveniencestore.ai/docs/takeaway](https://theconveniencestore.ai/docs/takeaway).
- **Support.** Write to [support@takeaway.theconveniencestore.ai](mailto:support@takeaway.theconveniencestore.ai).
- **Status.** We post status updates on X at [@AayushStack](https://x.com/AayushStack).

## Contributing

Pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md). Contributors sign our [Contributor License Agreement](CLA.md) on their first pull request. [BUILD_RECEIPT.md](BUILD_RECEIPT.md) shows how Takeaway was built. To report a security problem, see [SECURITY.md](SECURITY.md).

## Licence

Copyright (C) 2026 Jino Labs. Licensed under the GNU Affero General Public License, version 3 only (AGPL-3.0-only). See [LICENSE](LICENSE).

- Run it, change it and host it yourself for free. If you let others use a changed version, including over a network, the AGPL requires you to publish your changes under the same licence.
- Jino Labs can also license its own code in Takeaway on other terms. That cannot cover the GPL code listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), so it applies only to builds without it. See [COMMERCIAL.md](COMMERCIAL.md).
- Code first released under the MIT licence keeps its notice in [LICENSE-MIT](LICENSE-MIT).
- Code ported from another project is used under GPL-3.0-or-later, whose text is in [LICENSE-GPL-3.0](LICENSE-GPL-3.0). [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md#ported-code) lists it. The Mac app includes it, so the app as shipped is available only under the AGPL.
- Bundled third-party code and fonts keep their own licences. These are the Pretendard font (SIL OFL 1.1, `crates/export-core/fonts/OFL.txt`), mdast-util-to-markdown (MIT, `crates/tiptap/vendor/mdast_util_to_markdown/LICENSE`), and the models, fonts and icons listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
