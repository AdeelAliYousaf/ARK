# Third-party dependencies

ARK's dependency graph is pinned by Cargo.lock and package-lock.json. This document records direct dependencies and design decisions. A distribution must also include the applicable notices for its complete transitive dependency graph and bundled assets.

| Component | License | Reason for use |
|---|---|---|
| [Tauri](https://github.com/tauri-apps/tauri) | MIT or Apache-2.0 | Existing Windows WebView2 foundation, IPC, tray, and bundler |
| [React](https://github.com/facebook/react) and [Vite](https://github.com/vitejs/vite) | MIT | Existing UI and build toolchain |
| [TypeScript](https://github.com/microsoft/TypeScript) | Apache-2.0 | Webview type checking |
| [Reqwest](https://github.com/seanmonstar/reqwest) | MIT or Apache-2.0 | Async HTTP client with JSON, streaming and Rustls TLS |
| [Scraper](https://github.com/rust-scraper/scraper) | ISC | HTML parsing and extraction of public source text |
| [RustCrypto SHA-2](https://github.com/RustCrypto/hashes) | MIT or Apache-2.0 | Existing hash implementation also used for persistent monitor evidence digests |
| [SearXNG](https://github.com/searxng/searxng) | AGPL-3.0-or-later | Optional independently installed local metasearch service |
| [Tokio](https://github.com/tokio-rs/tokio) | MIT | Async requests and cancellation |
| [rusqlite](https://github.com/rusqlite/rusqlite) and [SQLite](https://sqlite.org/) | MIT bindings and public-domain SQLite engine | Bundled durable local memory and FTS5 retrieval |
| [windows-rs](https://github.com/microsoft/windows-rs) | MIT or Apache-2.0 | Native Rust bindings for Windows COM, SAPI, accessibility, screen capture, and input |
| [png](https://github.com/image-rs/image-png) | MIT or Apache-2.0 | Encode bounded screen observations for local vision inference |
| [Serde](https://github.com/serde-rs/serde), [thiserror](https://github.com/dtolnay/thiserror), [tracing](https://github.com/tokio-rs/tracing) | MIT or Apache-2.0 | Typed data, errors, and diagnostics |
| [Ollama](https://github.com/ollama/ollama) | MIT for the runtime | User-installed inference service |
| [Qwen3.5 4B](https://huggingface.co/Qwen/Qwen3.5-4B) | Apache-2.0 | Default model weights, installed independently through Ollama |
| [Sherpa-ONNX](https://github.com/k2-fsa/sherpa-onnx) and [ONNX Runtime](https://github.com/microsoft/onnxruntime) | Apache-2.0 and MIT, respectively | CPU speech synthesis using the Sherpa-ONNX 2 Rust bindings |
| [Kokoro 82M](https://huggingface.co/hexgrad/Kokoro-82M) | Apache-2.0 model | Default offline voice model. ARK installs weights and lexicons separately using upstream release assets. |
| [CPAL](https://github.com/RustAudio/cpal) | Apache-2.0 | Windows PCM capture and playback |
| [whisper-rs](https://codeberg.org/tazz4843/whisper-rs) and [whisper.cpp](https://github.com/ggml-org/whisper.cpp) | Unlicense and MIT, respectively | Local GGML speech recognition |

Vite and TypeScript are build-time tooling. ARK uses Windows system fonts. The initial interface draws its geometric core in CSS and ships no model weights.
