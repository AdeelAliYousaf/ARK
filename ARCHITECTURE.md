# Architecture

The desktop has one local Tauri webview. React owns the visible conversation and uses typed Tauri IPC. Rust validates the configuration, verifies the selected model, serializes chat to Ollama and streams text back on a dedicated channel. The frontend keeps completed user/assistant pairs in the session. Closing the window hides it in the system tray. Quitting ends the visible session. Completed desktop exchanges and owner-saved facts persist in local memory.

| Component | Responsibility |
|---|---|
| `src/` | Command Center, installed model selection, session activity, and keyboard interaction |
| `src-tauri/` | Tauri entry point, configuration path, native tray, structured diagnostic events, single in-flight request, and cancellation |
| `src-tauri/src/voice.rs` | In-process Windows SAPI playback on blocking COM workers |
| `src-tauri/src/stt.rs` | Local Whisper transcription shared by desktop dictation and AI calls |
| `crates/ark-core/` | Configuration validation, Ollama discovery, ARK identity and runtime context, read-only tools, conversation budgeting, and NDJSON parsing |

The workspace retains the existing Tauri scaffold layout. Implemented Rust components move into independent crates when a subsystem needs a separate lifecycle or dependency boundary.

The default context is 4,096 tokens, with 768 reserved for output. A conservative UTF-8 byte budget removes the oldest complete turns and reserves space for ARK's instructions, live facts, tool exchange, and the model's chat template. The desktop uses the same input limit as Rust. Ollama applies its own tokenizer and context limit.

## Persistent memory

Rust owns a versioned SQLite database in Tauri's application data directory, with WAL transactions and a synchronized connection. The Memory page exposes search, pagination, saving and editing facts, individual deletion, clear-all, and a persisted recall/recording switch. Explicit desktop messages beginning with "remember that", "please remember that", or "remember:" become durable facts after a successful response. Other completed exchanges are stored as timestamped episodes, deduplicated and retained up to 5,000 entries. The database contains conversation text in plaintext under the current Windows user profile.

Before generation, SQLite FTS5 ranks relevant past exchanges and facts using tokenized, stemmed full-text matching. Recent saved facts and explicit recall requests provide fallback context. Serialized memory is bounded by the available model context (up to 900 UTF-8 bytes), reducing the older conversation allowance while preserving the current input. Historical memories are quoted as potentially stale data and retain their source category. The assistant must prefer current user statements and native facts. Memory is injected on initial generation, CPU retry and tool follow-up. Phone calls use their isolated in-call context. Disabled memory does not record or recall desktop exchanges. Database failures are reported without disabling ordinary chat. The smoke test sets ARK_MEMORY_PATH to an isolated temporary file.

## Conversation runtime

The desktop starts preloading a selected local conversation model while the user can type. It warms the stable conversation prompt with a short private inference before serving the first turn. Preloading, text replies, and spoken replies use the same Ollama runner options, including the configured GPU layer count. ARK gives the runner a thirty-minute idle timeout by default. Set `keep_alive_seconds` to zero to skip model preloading and unload the model after each inference. [Ollama model preloading and retention](https://docs.ollama.com/faq#how-can-i-preload-a-model-into-ollama-to-get-faster-response-times)

Rust inserts the ARK system instructions after trimming history and rebuilds the native clock snapshot for every Ollama chat request, including retries and tool follow-ups. The snapshot uses the host's local calendar and UTC offset, plus the Windows timezone identifier. Yesterday and tomorrow are adjacent calendar dates, so they remain correct across midnight and daylight-saving changes. [Windows timezone API](https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/nf-timezoneapi-getdynamictimezoneinformation)

The runtime snapshot includes a loopback inventory check so installed model facts are available even when a model answers directly. Models that support tools receive two read-only functions. `get_local_time` reads the native clock again, and `get_runtime_status` refreshes the inventory check and reports platform and desktop capability state. Rust validates tool names and arguments and allows one tool round per turn. Speech status distinguishes configuration, installed voice files, and verified connectivity. The inference context contains only credential availability. [Ollama tool calling](https://docs.ollama.com/capabilities/tool-calling)

A server error with HTTP 500 before any text triggers one CPU-only retry. Both attempts share the original 180-second deadline and cancellation token. Successful fallback appears in Activity. Set `cpu_only` to start directly on CPU if a device's GPU runner is unreliable. CPU mode caps Ollama threads at four to protect desktop responsiveness. [Ollama runner options](https://github.com/ollama/ollama/blob/main/api/types.go)

A cancellation token races against the stream. Cancelling drops the HTTP response and releases the desktop request slot. Server-side computation may take time to wind down. The frontend discards incomplete turns and restores the user prompt.

Manual dictation opens the Windows default input for up to 12 seconds, returns one recognized phrase, and closes on cancellation, microphone mute, or window close. Transcription enters the draft. Automatic speech streams a concise opening while chat generation continues. The speech lane coordinates playback and microphone capture so that push-to-talk can interrupt both playback and generation. [Speech synthesis](docs/speech.md)



## Windows screen control

The Screen Control page starts a bounded task against a locally enumerated top-level window. Rust validates the window identifier, process and owning thread, activates it, captures the visible client rectangle through GDI, and encodes a bounded PNG. Windows UI Automation supplements the screenshot with visible interactive control labels and normalized centers through a bounded traversal. Input values and password contents are excluded from the accessibility metadata. Screenshots and task state are held in memory for the active task.

The local Ollama vision model receives the owner task, screenshot, control labels and a limited history of delivered actions. It returns a strict typed JSON decision. Rust accepts clicks, double-clicks, right-clicks, scrolling, bounded Unicode text and a fixed set of keys. Completion and blocked decisions end the task. A proposed action is held in Rust and exposed for explicit owner approval, with a screenshot and point marker. Approval binds to the current session and one pending proposal, expires after three minutes, and is consumed before input.

Before sending Windows input, Rust activates and validates the same window, compares its fresh client bounds, title and visible pixels with the approved image, checks the intended pointer position or keyboard focus, and checks cancellation. Input is sent through SendInput. A subsequent observation records the delivered input and any before-and-after control labels. The model uses this evidence to verify the task and decide the next step. Repetition of an identical action after the target control label has changed pauses the task. The operation stops on cancellation, focus loss, unavailable capture, or its 20-action and 40-observation limits. The owner can select a different window by starting a new task.

## Internet intelligence

`ark-core::internet` owns public HTTPS/HTTP retrieval, local SearXNG JSON search, optional HTML search fallback, bounded HTML extraction and temporary evidence reports. Ollama uses the intent policy before generation or the validated `web_research` function for ambiguous factual questions, with a bounded local JSON classifier for ambiguous questions on models without native tools. Retrieved data is passed as a quoted evidence payload with a source ID and separate extraction status. The desktop receives observable progress via its own IPC channel and renders the evidence alongside the streamed answer. External content is never authorized to execute tools or writes. Research shares the foreground generation token and deadline, and researched turns are excluded from persistent episodes.

SQLite schema version 2 adds owner-authorized monitors. A local scheduler checks at most one due monitor per minute while idle, uses fresh evidence rather than the report cache, writes a content digest and deduplicated change count, and cancels its request when foreground desktop work takes priority. [Internet configuration and security](docs/internet.md) · [Measured retrieval](benchmarks/2026-12-20-internet.md)
