# Speech

Open **Voice** in ARK to choose a provider, preview a voice, and set speed and volume. Use **Save settings** to apply the voice to conversations. **Speak the full response automatically** streams each spoken clause with an offline provider while the response appears on screen. **Read last response aloud** reads a completed response. **Buffer manual Kokoro playback** prepares that manual reading in memory before playback.

| Provider | Setup | Playback |
|---|---|---|
| Kokoro 82M | Use the compact English pack for `bm_george` and `bm_lewis`. Install the expanded pack for `bm_daniel` and its other English voices. | Default provider. Sherpa-ONNX runs local CPU or CUDA inference. The CUDA development build prefers full-precision weights when available. A local synthesis failure announces the switch to the configured Windows voice. |
| Windows SAPI | Select a voice installed in Windows, or keep its default. | Lightweight local playback and the fallback for Kokoro. |
| ElevenLabs | Select ElevenLabs, enter the voice ID, save settings and store the API key. Use **Check usage** to read subscription usage when the key has that permission. | Each preview or response requires a native confirmation before text leaves the device. The dialog defaults to No. Automatic read-aloud is available for offline providers. Paid provider failures are shown in ARK. |

Use **Preview voice** to audition the displayed settings before saving them. **Stop speech** interrupts playback. **Interrupt & dictate** cancels speech and any ongoing response generation before opening the microphone. ARK's mute control also stops dictation.

## Local speech recognition

Desktop dictation and AI calls use `models/stt/ggml-small-q5_1.bin`. Keep the file under the project root for debug builds. For a release build or installed copy, place `models/stt/ggml-small-q5_1.bin` next to `ark.exe`. ARK verifies the model's SHA-256 before loading it on first use, keeps it in memory for subsequent turns, and reports missing or invalid files. Inference runs locally on the CPU with automatic language detection.

Select **Dictate**, wait for **Listening**, then speak one utterance and pause. ARK closes the default Windows microphone after detecting the pause or reaching 12 seconds, then inserts the transcription into the draft. **Stop mic** and **Cancel dictation** cancel the active operation.

## Local packs and data

The first Windows build downloads the Sherpa-ONNX 2 native SDK through the pinned Rust binding. Voice model weights are managed separately from the executable.

The Voice panel lists the supported packs. **Download** verifies publisher-supplied SHA-256 digests and installs through a staging directory. For an existing compact pack, only the missing English lexicon is downloaded. **Remove** applies to ARK-managed model files. To use an existing extracted pack, set `ARK_TTS_MODEL_DIR` to the parent directory of the named pack folders. With a development build, ARK also checks the project's `models/tts` directory.

Sherpa-ONNX 2 uses a lexicon for these Kokoro packs. The compact pack uses Sherpa's published English lexicon. The expanded pack overlays UK pronunciations on a broader English lexicon for British voices. Newly extracted model packs omit the legacy eSpeak data that the runtime no longer reads. The current packs expose their English voices in ARK. [Sherpa-ONNX Kokoro documentation](https://k2-fsa.github.io/sherpa/onnx/tts/pretrained_models/kokoro.html) · [Sherpa-ONNX runtime change](https://github.com/k2-fsa/sherpa-onnx/issues/3731)

Preference settings live in `speech.json` under ARK's configuration directory, normally `%APPDATA%\com.adeel.ark`. The API key lives in the current user's Windows Credential Manager under `com.adeel.ark/ElevenLabs`. Only the presence of a key and any credential-store error reach the Voice UI after saving. ElevenLabs synthesis uses its streaming HTTPS endpoint. Usage reads the subscription's character count and limit without sending conversation text. [Windows Credential Manager](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw) · [ElevenLabs streaming](https://elevenlabs.io/docs/api-reference/text-to-speech/stream) · [ElevenLabs subscription usage](https://elevenlabs.io/docs/api-reference/user/subscription/get)

## PCM and verification

All three providers produce mono 24 kHz PCM. Automatic speech queues every prose clause as Ollama tokens arrive, including the final fragment, and omits fenced code. Abbreviations and decimals stay out of the boundary decisions. A very short opening can share one Kokoro run with the following clause, with a comma for the pause. Kokoro renders complete clauses and trims only outer digital silence. The playback queue holds up to roughly four seconds of audio, and Kokoro can synthesize the next clause while the device plays the current one. Kokoro prepares its session while the first clause is being generated, reuses one warm session across turns, and unloads it after thirty idle minutes.

The same Ollama inference chooses a neutral, happy, concerned, serious, reassuring, humorous, or urgent delivery from the conversation. Rust removes the cue and maps it to modest changes in Kokoro's supported speed range and to the quiet retained at clause and sentence edges. Wording and punctuation guide emphasis. The voice remains `bm_george` by default. The audio core follows RMS on samples sent to the device, and a future SIP adapter can consume the same provider output. [Sherpa-ONNX Kokoro generation example](https://github.com/k2-fsa/sherpa-onnx/blob/master/cxx-api-examples/kokoro-tts-en-cxx-api.cc)

The example Ollama profile requests 16 GPU layers to reserve dedicated VRAM for Kokoro on the GTX 1050. Text and voiced turns share a cap of up to three Ollama CPU threads unless the configuration sets a thread count. Kokoro defaults to up to two CPU threads, the fastest setting in the local thread sweep.

## CUDA development runtime

The Windows development launcher detects the CUDA-enabled Sherpa-ONNX 2.0.4 runtime in `models/tts/cuda-runtime/` and enables the `cuda-tts` Cargo feature. This directory contains the Sherpa and ONNX Runtime import libraries and DLLs, the CUDA 12 runtime and cuBLAS DLLs, and cuDNN 9.10.2 for Pascal GPU compatibility. The regular static build continues to use CPU inference. Launch the CUDA-enabled development build with `npm run tauri dev`.

The expanded Kokoro pack can retain both `model.int8.onnx` and `model.onnx`. CUDA uses the full-precision graph, while the CPU path uses the existing INT8 graph. With automatic speech enabled, ARK loads the voice in the background after preloading Ollama and warms the CUDA inference session without playing sound. Both models remain resident for thirty minutes of inactivity.

Optional local pronunciations can be stored in `lexicon-custom-en.txt` under `%LOCALAPPDATA%\com.adeel.ark\voices`. ARK loads this lexicon after the downloaded English lexicons. When a spoken clause contains a word absent from the available lexicons, Windows SAPI reads that clause using the configured local voice and Kokoro resumes with the next supported clause.

```powershell
cargo test --workspace --locked
cargo test -p ark --locked live_thread_sweep -- --ignored --nocapture
powershell -NoProfile -File scripts/benchmark-tts.ps1
$env:ARK_SMOKE_TTS = '1'
node tests/desktop-smoke.mjs
```

The desktop voice test measures the time to first audible PCM, per-segment synthesis, the longest gap between voiced segments, and queue underruns on the Windows output callback. This excludes the speaker's physical latency. The standalone benchmark adds CPU time and peak working set. Kokoro can underrun when CPU synthesis takes longer than playback of the preceding clause. Live ElevenLabs tests require a suitable API key, configured voice, and approval for the test request.

For an isolated voice-conversation test, set `ARK_CONFIG_PATH` to the included example Ollama profile and `ARK_SPEECH_SETTINGS_PATH` to a separate JSON file containing `{"auto_read":true}`. Set both `ARK_SMOKE_TTS=1` and `ARK_SMOKE_CONVERSATION=1` before the desktop smoke test. It reports first token, first audible PCM, longest transition and queue underrun durations.
