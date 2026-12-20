<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/mark-dark.svg">
    <img src=".github/assets/mark-light.svg" width="96" height="96" alt="Takeaway mark, a ring and dot">
  </picture>
</p>

<h1 align="center">Takeaway</h1>

<p align="center">
  <strong>Open-source meeting notes for your Mac. No bot joins the call.</strong>
</p>

<p align="center">
  <a href="https://theconveniencestore.ai/takeaway?ref=github">Download</a> ·
  <a href="https://theconveniencestore.ai/docs/takeaway">Docs</a> ·
  <a href="https://theconveniencestore.ai/takeaway#plans">Plans</a> ·
  <a href="mailto:support@takeaway.theconveniencestore.ai">Support</a>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/licence-AGPL--3.0--only-1f4fb8?style=flat-square" alt="Licence AGPL-3.0-only"></a>
  <img src="https://img.shields.io/badge/macOS-15%2B-1f4fb8?style=flat-square" alt="macOS 15 or later">
  <img src="https://img.shields.io/badge/Apple-silicon-1f4fb8?style=flat-square" alt="Apple silicon">
</p>

Takeaway records your mic and your Mac's sound, so nobody joins the meeting. When it ends you get the full transcript, a clean copy without the ums and ahs, and short notes. Everything is saved on your Mac, and the whole app's code is here.

<p align="center">
  <a href="https://theconveniencestore.ai/takeaway?ref=github">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset=".github/assets/note-dark.webp">
      <img src=".github/assets/note-light.webp" width="900" alt="A meeting open on the Clean notes tab, with topics, decisions and next steps, shown with demo data">
    </picture>
  </a>
</p>

- **No bot.** Nothing joins your call. Takeaway listens on your Mac.
- **Yours.** Notes, transcripts and recordings live in a local library on your Mac.
- **Open.** The whole app is open source under the AGPL.

## Download

**[Download Takeaway for Mac](https://theconveniencestore.ai/takeaway?ref=github)**

macOS 15 or later. Apple silicon. Signed and notarised by Apple. The app needs a free Takeaway account. Plans and the free trial are on the [Takeaway page](https://theconveniencestore.ai/takeaway#plans).

Download Takeaway only from theconveniencestore.ai/takeaway.

## Features

- **Clean copy.** The transcript without filler words, one paragraph per speaker. Made on your Mac.
- **Clean notes.** A short write-up of decisions and next steps, shaped by templates you can change.
- **Ask anything.** Chat about one meeting or all of them. Edits it suggests wait for you to apply them.
- **Search.** Press ⌘K to find words in any note or transcript.
- **Calendar.** A reminder before each meeting, with Join and record in one click.
- **60 languages.** The hosted plan works out the language from the audio, even in mixed calls.
- **Locked notes.** Touch ID or your Mac password to open a note.
- **Export.** PDF, TXT, Markdown or Org.

## How it works

1. **Record.** Press Start recording, or Join and record from a reminder. Takeaway records you and the call separately.
2. **Transcribe.** When you press Stop, the meeting is transcribed. It runs on your Mac with an on-device model, with your own provider key, or on a hosted plan.
3. **Get the takeaway.** Read the notes, skim the clean copy, or check the full transcript with speakers.

## Privacy

Your library stays on your Mac. Provider keys and your sign-in are kept in the Keychain. On a hosted plan your audio passes through our server without being stored, and the speech provider deletes it once it is transcribed. Usage data and error reports are off until you turn them on. Read [Your data and privacy](docs/guides/privacy.md).

## For AI agents

Takeaway ships a command-line tool and an MCP server, so your agent can search and read your meetings. One click on the Coding agents page connects Claude Code, Codex, Cursor or OpenCode. Edits an agent suggests wait for your approval, and locked notes stay hidden. Read [Using Takeaway with your AI](docs/guides/agents.md).

## Build from source

A build you make yourself from this source runs on your own keys or on-device models, with no sign-in step.

| | Downloaded app | In a build from source |
| --- | --- | --- |
| Account | Free Takeaway account | No sign-in step |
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
