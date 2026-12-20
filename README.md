# ARK | Autonomous Reasoning Kernel

**Intelligence beyond the interface.**  
Developed by Adeel Ali Yousaf.

ARK is a local-first Windows desktop assistant. This development build provides a command center, local streamed conversations, model discovery, native tray behavior, and a Windows speech fallback. See [implementation status](IMPLEMENTATION_STATUS.md) for verification and remaining release criteria.

## Run on Windows

Install Node.js 24 LTS or later, Rust stable with the MSVC target, Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK, Microsoft Edge WebView2 Runtime, and [Ollama for Windows](https://ollama.com/download/windows). Building Whisper also requires CMake on `PATH` and LLVM's `libclang.dll` on `PATH` or in the directory specified by `LIBCLANG_PATH`. Open a fresh terminal after installing build tools so it sees the updated `PATH`. [Windows prerequisites](https://v2.tauri.app/start/prerequisites/) · [Windows installer](https://v2.tauri.app/distribute/windows-installer/)

From the project folder, with Ollama running:

```powershell
npm.cmd ci
powershell -NoProfile -File scripts/setup-models.ps1
npm.cmd run tauri dev
```

The desktop dev command builds the frontend into `dist` and loads those local assets without the dev HTTP server or Vite HMR. Rebuild and restart it after frontend changes.

The setup script checks the local Ollama model list before downloading anything. In ARK, open **Intelligence** to change models or refresh the connection. Open **Voice** to install a local Kokoro pack, audition voices, and choose how ARK reads responses. The default voice is `bm_george`, with Windows SAPI as its local fallback. **Dictate** transcribes one utterance into the draft using the Windows default microphone and `models/stt/ggml-small-q5_1.bin`. Close the window to move ARK to the tray, or use **Quit ARK** in the tray menu. [Speech setup and verification](docs/speech.md)

ARK looks for `config.json` in its Tauri configuration directory, typically `%APPDATA%\com.adeel.ark`. Open **Intelligence** for the resolved path. Copy `config.example.json` there to override defaults and restart ARK. Settings cover the numeric loopback URL, model, context length, response length, temperature, model retention, and CPU-only mode.

Open **Screen Control** in the workspace to control a visible Windows application with a local vision-capable model. Select the target window, describe the task, and choose **Observe and plan**. ARK displays the captured window and proposed action for review. Approve each input to continue, or stop the task at any time. ARK uses a new observation after delivered input to determine the next action.

Open **Intelligence** to configure internet research for this session and authorize recurring public evidence monitoring. ARK can retrieve public web information automatically, with source evidence shown alongside replies. Follow the [internet intelligence guide](docs/internet.md) for the optional self-hosted SearXNG service, configuration, security boundaries and tests.

## Verify or package

```powershell
npm.cmd run lint
npm.cmd run build
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo test -p ark-core live_ollama_stream -- --ignored --nocapture
npm.cmd run tauri build -- --debug --no-bundle
node tests/desktop-smoke.mjs
npm.cmd run tauri build
```

Set `$env:ARK_SMOKE_SPEECH = '1'` before the desktop smoke test to include a short playback through the Windows default speaker.

The last command targets an NSIS installer under `target\release\bundle\nsis`. Local builds are unsigned unless a signing identity is configured. Use Windows **Settings → Apps → Installed apps** to uninstall an installed copy. Delete the ARK configuration directory separately if you want to remove your preferences. Ollama and its models have their own uninstall lifecycle. [Windows code signing](https://v2.tauri.app/distribute/sign/windows/)

Run `powershell -NoProfile -File scripts/health-check.ps1` to inspect system hardware, SDK availability and local Ollama connectivity.

## Calling prerequisites

The intended deployment uses a private Asterisk host, an approved Linphone endpoint, and an ARI-controlled media bridge. Follow the [private Asterisk and Linphone lab guide](docs/telephony.md) for registration, a foreground voice test, and separate locked-screen acceptance. WSL2 installation requires an elevated session and can require a restart. [WSL setup](https://learn.microsoft.com/en-us/windows/wsl/install) · [Linphone push delivery](https://wiki.linphone.org/xwiki/wiki/public/view/Linphone/Sending%20push%20notification%20to%20Linphone%20mobile%20Apps/)
