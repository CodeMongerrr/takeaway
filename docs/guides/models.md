---
title: Models and keys
order: 40
summary: Choose how Takeaway transcribes and summarises, with an on-device model, your own provider key, or a Takeaway account.
---

## Three ways to run Takeaway

Takeaway needs one model to transcribe speech and one to write summaries. You can use a model on your Mac, a provider you hold a key for, or a Takeaway account.

## Where the settings live

Open **Settings**. **Transcription** sets the speech model. **Intelligence** sets the model that writes summaries.

**Model being used** shows the active provider and model. **Configure providers** lists the providers you can set up.

## Download an on-device model

On-device transcription keeps audio on your Mac. Soniqo requires Apple Silicon. Apple Speech requires macOS 26 or later.

1. Open **Settings** and choose **Transcription**.
2. Select **Manage local models**.
3. Select **Download** beside a model and wait until the row reads Downloaded.
4. Select **Use** on that row.

Select **Delete** on the same row to remove a model.

While a model downloads, its row in **Manage local models** shows **Downloading** and a percentage. A notice in the sidebar shows the model and its progress. An open note shows **Getting the speech model** with a progress bar and how many MB are done. If the download fails, select **Retry** on that line.

Speaker labels use a separate model. A local run downloads it the first time it needs it, so it isn't fetched if you only use hosted transcription. While it downloads, the sidebar notice lists it as **Speaker labels** with its percentage.

For summaries on your Mac, choose Apple Intelligence, Ollama or LM Studio in **Intelligence**. Apple Intelligence needs macOS 26 on a Mac that supports it, with Apple Intelligence turned on in System Settings. Ollama and LM Studio need their own app running on your Mac with a model loaded. None of them needs a key. On-device models can take a few minutes to warm up before summary text appears.

## Add a provider key

1. Open **Settings** and choose **Transcription** or **Intelligence**.
2. If Takeaway is in use, select **Use your own key**.
3. Under **Configure providers**, find the provider and select its card.
4. Fill in **API key**. Most cards also show a **Base URL**.
5. Press Return to save. The key is kept in your Mac's Keychain.
6. Under **Model being used**, pick the provider, then pick a model.

## Providers in the list

In **Transcription**, **Configure providers** lists Deepgram, AssemblyAI, OpenAI, OpenRouter, Z.AI, SiliconFlow, Google Gemini, Google Cloud Speech-to-Text, Amazon Transcribe, Azure AI Speech, ElevenLabs, Soniox, Meta Muse, Speechmatics, Groq, Mistral, Rev AI, Gladia, Cartesia, Cloudflare Workers AI, Together AI, xAI, Smallest AI, Amazon Bedrock, pyannoteAI, Cohere and Custom.

In **Intelligence**, it lists OpenAI, Anthropic, Google Gemini, OpenRouter, Venice, Moonshot AI, Z.AI, DeepSeek, Alibaba Cloud Model Studio, SiliconFlow, Amazon Bedrock, Azure OpenAI, Google Vertex AI, Azure AI Foundry, Groq, Ollama, xAI, Mistral, Meta Muse, Together AI, Cohere, Fireworks AI, Cloudflare Workers AI, Cerebras, LM Studio, Unsloth and Custom.

## Use Takeaway's own models

The Takeaway app you download needs a free Takeaway account, even if you only use your own key or an on-device model. Your own key or an on-device model works without a paid plan. A build made from source needs no account. Once you've signed in, Takeaway keeps working offline.

Takeaway is also a provider under **Model being used** on both pages. Your 14-day free trial or a plan covers Takeaway's transcription and AI. In **Intelligence**, Auto picks the model for you, or you can choose one from the list. See [Account and plans](account.md). With this provider, your audio and transcripts go to our servers and to the speech and AI providers we use.

1. Open **Settings** and choose **Account**.
2. Select **Get started**. Your browser opens.
3. Sign in, then press Allow to come back to Takeaway.

If the browser doesn't open, select **Open sign-in** on the **Browser didn't open?** line. It opens the same sign-in page again.

After **Sign out**, Takeaway shows the sign-in screen until you sign in again. See [Privacy](privacy.md).
