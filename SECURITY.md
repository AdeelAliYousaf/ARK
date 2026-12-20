# Security model

Conversation inference uses the configured numeric loopback Ollama endpoint. Eligible public research questions may be sent to the selected search provider. The Ollama HTTP client ignores proxies and redirects. ARK checks remote metadata on the selected model before submitting conversation content and filters cloud aliases from discovery. This assumes the Ollama service and its local model registry are trusted. For defense in depth, disable Ollama cloud features through its supported local configuration.

The desktop serves local UI assets with a content security policy. Its webview has no shell, opener, filesystem, or remote-page permissions. Model output is rendered as text and has no path to tool execution. The configuration contains model and connection settings only. Diagnostic events contain status and timing, excluding prompt and response content.

The owner starts each microphone session with the Dictate control. The desktop uses in-process Windows recognition, displays microphone activity across views, and sends transcripts to the draft for review. Windows owns the local speech device and recognizer. ARK's microphone mute prevents new capture and cancels active dictation. Speech playback treats model output as text and disables SAPI markup parsing.

Future integrations require authorization at the native execution boundary. Grants must bind the exact action and target. High-impact or externally visible actions require separate approval. Tool inputs and outputs must be validated. Screen perception must be explicit, scoped, and visibly indicated. Secrets must go through a protected credential store. Never route SIP or administrative endpoints over public interfaces by default.

## Public internet retrieval

See [the internet intelligence guide](docs/internet.md#security-and-privacy) for the public DNS and redirect checks, trusted loopback boundary, response limits, untrusted evidence handling, temporary cache, monitoring authorization and current limitations. Public network retrieval is restricted to read-only requests. Screen Control continues to require its existing separate owner approval for each delivered input.

