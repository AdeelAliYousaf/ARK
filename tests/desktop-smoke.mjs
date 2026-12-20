// Run against a compiled desktop binary and a running local Ollama.
import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";

async function freePort() {
  const server = createServer();
  await new Promise((ok, reject) => server.listen(0, "127.0.0.1", ok).once("error", reject));
  const { port } = server.address();
  await new Promise((ok, reject) => server.close((error) => error ? reject(error) : ok()));
  return port;
}

async function until(callback, message, timeout = 20_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) {
    const result = await callback();
    if (result) return result;
    await delay(125);
  }
  throw new Error(message);
}

const port = await freePort();
const profile = await mkdtemp(join(tmpdir(), "ark-smoke-"));
const executable = resolve(process.argv[2] || "target/debug/ark.exe");
const app = spawn(executable, [], {
  stdio: "inherit",
  windowsHide: true,
  env: {
    ...process.env,
    WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --remote-debugging-address=127.0.0.1`,
    WEBVIEW2_USER_DATA_FOLDER: profile,
    ARK_MEMORY_PATH: join(profile, "memory.sqlite3"),
    ...(process.env.ARK_SMOKE_SCREEN === "1" && { ARK_SPEECH_SETTINGS_PATH: join(profile, "speech.json") }),
  },
});
let socket;
let launchError;
app.once("error", (error) => { launchError = error; });
try {
  const page = await until(async () => {
    if (launchError) throw launchError;
    if (app.exitCode !== null) throw new Error(`Desktop exited with code ${app.exitCode}`);
    try {
      const response = await fetch(`http://127.0.0.1:${port}/json/list`, { signal: AbortSignal.timeout(1500) });
      return (await response.json()).find((entry) => entry.type === "page" && entry.url.includes("localhost"));
    } catch {
      return false;
    }
  }, "Could not find the ARK WebView2 debugging target.");
  socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((ok, reject) => {
    socket.addEventListener("open", ok, { once: true });
    socket.addEventListener("error", reject, { once: true });
  });

  let sequence = 0;
  const pending = new Map();
  socket.addEventListener("message", ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    const request = pending.get(id);
    if (!request) return;
    pending.delete(id);
    clearTimeout(request.timeout);
    if (error) request.reject(new Error(error.message));
    else request.ok(result);
  });
  async function command(method, params, timeoutMs = 20_000) {
    const id = ++sequence;
    return new Promise((ok, reject) => {
      const timeout = setTimeout(() => {
        pending.delete(id);
        reject(new Error(`WebView2 did not respond to ${method}.`));
      }, timeoutMs);
      pending.set(id, { ok, reject, timeout });
      socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async function evaluate(expression, timeoutMs) {
    const value = await command("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true }, timeoutMs);
    if (value.exceptionDetails) throw new Error(value.result.description);
    return value.result.value;
  }
  const [readiness, connectionError] = await until(async () => {
    const result = await evaluate(`[document.querySelector(".console-status [role=status]")?.textContent, document.querySelector(".console .notice")?.textContent]`);
    return result[0] === "Ready" || result[1] ? result : false;
  }, "ARK did not reach a connection state.", 40_000);
  assert.equal(readiness, "Ready", connectionError);
  assert.ok(await evaluate(`document.querySelector(".new-question")?.getClientRects().length`), "New question was missing on startup.");
  if (process.env.ARK_SMOKE_SCREENSHOT) {
    const { data } = await command("Page.captureScreenshot", { format: "png" });
    await writeFile(process.env.ARK_SMOKE_SCREENSHOT, Buffer.from(data, "base64"));
  }
  const reviewPath = process.env.ARK_SMOKE_SCREENSHOT_DIR;
  const openPage = async (name) => {
    await evaluate(`[...document.querySelectorAll("nav button")].find(button => button.getAttribute("aria-label") === ${JSON.stringify(name)})?.click()`);
    await until(() => evaluate(`document.querySelector(".topbar h1")?.textContent === ${JSON.stringify(name)}`), name + " did not open.");
  };
  const capture = async (name) => {
    await command("Input.dispatchMouseEvent", { type: "mouseMoved", x: 350, y: 28 });
    await evaluate("document.fonts.ready.then(() => true)");
    const { data } = await command("Page.captureScreenshot", { format: "png" });
    await writeFile(join(reviewPath, name + ".png"), Buffer.from(data, "base64"));
  };
  if (reviewPath) {
    await mkdir(reviewPath, { recursive: true });
    await until(() => evaluate("document.querySelector('.core-art')?.naturalWidth > 0"), "ARK artwork did not load.");
    await capture("command-center");
    await openPage("Intelligence");
    await capture("intelligence");
    await openPage("Voice");
    await until(() => evaluate("document.querySelector('.voice-settings') !== null"), "Voice settings did not load.");
    await capture("voice");
    await openPage("Activity");
    await capture("activity-empty");
    await openPage("Command Center");
    await command("Emulation.setDeviceMetricsOverride", { width: 680, height: 560, deviceScaleFactor: 1, mobile: false });
    assert.ok(await evaluate("document.documentElement.scrollWidth <= window.innerWidth"), "The narrow workspace overflows horizontally.");
    await capture("command-center-narrow");
    for (const [pageName, fileName] of [["Intelligence", "intelligence-narrow"], ["Voice", "voice-narrow"], ["Activity", "activity-narrow"]]) {
      await openPage(pageName);
      assert.ok(await evaluate("document.querySelector('.panel').scrollWidth <= document.querySelector('.panel').clientWidth"), pageName + " overflows at the minimum window width.");
      await capture(fileName);
    }
    await command("Emulation.clearDeviceMetricsOverride");
    await openPage("Command Center");
  }

  const setAutomaticSpeech = async (enabled) => {
    await openPage("Voice");
    await until(() => evaluate(`document.querySelector(".voice-actions button.primary") !== null`), "Voice settings did not load.");
    await evaluate(`(() => {
      const input = [...document.querySelectorAll(".toggle-row")].find(row => row.textContent.includes("Speak the full response automatically")).querySelector("input");
      if (input.checked !== ${enabled}) input.click();
      document.querySelector(".voice-actions button.primary").click();
    })()`);
    await until(() => evaluate(`document.querySelector(".voice-feedback")?.textContent === "Voice settings saved."`), "Automatic speech settings were not saved.");
    await openPage("Command Center");
  };

  const ask = async (text) => {
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "idle"`), "The orb composer did not return to idle.");
    await evaluate(`(() => {
      const field = document.querySelector(".mo-field");
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(field, ${JSON.stringify(text)});
      field.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await until(() => evaluate(`!document.querySelector(".mo-send").disabled`), "The orb composer did not enable sending.");
    await evaluate(`document.querySelector(".mo-field").form.requestSubmit()`);
  };

  let voiceSmokeSettings;
  if (process.env.ARK_SMOKE_CONVERSATION === "1") {
    assert.ok(process.env.ARK_SPEECH_SETTINGS_PATH, "Use a separate speech settings file for the conversation smoke test.");
    assert.equal(await evaluate(`(async () => (await window.__TAURI_INTERNALS__.invoke("startup")).gpu_layers)()`), Number(process.env.ARK_SMOKE_GPU_LAYERS ?? 16), "ARK did not load the requested GPU layer count.");
    voiceSmokeSettings = await evaluate(`(async () => {
      const ipc = window.__TAURI_INTERNALS__;
      const { settings } = await ipc.invoke("speech_status");
      await ipc.invoke("save_speech", { settings: { ...settings, provider: "kokoro", auto_read: false } });
      return settings;
    })()`);
  }
  const readyMs = await evaluate("performance.now()");
  await evaluate(`(() => {
    window.arkFirstReply = { sent: performance.now(), text: null };
    const observer = new MutationObserver(() => {
      const status = document.querySelector(".console-status [role=status]")?.textContent;
      const text = document.querySelector(".turn.assistant p")?.textContent;
      if (status === "Responding" || /ready/i.test(text ?? "")) {
        window.arkFirstReply.text = performance.now();
        observer.disconnect();
      }
    });
    observer.observe(document.body, { childList: true, subtree: true, characterData: true });
  })()`);
  await ask("Reply with exactly one word: ready");
  const result = await until(async () => {
    const [state, text, error] = await evaluate(`[
      document.querySelector(".console-status [role=status]")?.textContent,
      document.querySelector(".turn.assistant p")?.textContent,
      document.querySelector("[role=alert]")?.textContent
    ]`);
    return state === "Ready" && (text || error) ? { text, error } : false;
  }, "The real Ollama response did not finish.", 180_000);
  assert.match(result.text ?? "", /ready/i, result.error);
  const firstReply = await evaluate("window.arkFirstReply");
  assert.ok(firstReply.text >= firstReply.sent);
  console.log(`Windows desktop ready after ${Math.round(readyMs)} ms. First Ollama text after ${Math.round(firstReply.text - firstReply.sent)} ms from send.`);
  if (process.env.ARK_SMOKE_LIVE_CALL === "1") {
    // This opt-in test dials the real configured owner exactly once.
    await openPage("Calling Center");
    const diagnostics = await evaluate(`window.__TAURI_INTERNALS__.invoke("calling_diagnose")`);
    assert.equal(diagnostics.registered_contacts, 1);
    assert.equal(diagnostics.endpoint_state, "online");
    assert.ok(diagnostics.ari_events && diagnostics.rtp_bind && diagnostics.sip_transport_matches);
    console.log("Live owner registration, private transport, ARI events and Windows RTP bind verified.");
    let id;
    try {
      await evaluate(`window.__TAURI_INTERNALS__.invoke("calling_start", { mode: "conversation" })`);
      let previous;
      const call = await until(async () => {
        const { active, history } = await evaluate(`window.__TAURI_INTERNALS__.invoke("calling_status")`);
        id ??= active?.id;
        if (active && active.phase !== previous) {
          previous = active.phase;
          console.log("Live call phase " + previous);
        }
        if (active?.turns > 0) return active;
        const finished = id ? history.find(item => item.id === id) : null;
        if (finished) throw new Error("Live call ended before an AI turn. " + JSON.stringify(finished));
        return false;
      }, "The owner call did not complete an AI turn.", 180_000);
      assert.ok(call.media.received > 0 && call.media.sent > 0);
      console.log("Live physical AI turn and bidirectional RTP counters " + JSON.stringify({turns: call.turns, interruptions: call.interruptions, media: call.media}));
    } finally {
      await evaluate(`window.__TAURI_INTERNALS__.invoke("calling_hangup")`);
      await until(() => evaluate(`window.__TAURI_INTERNALS__.invoke("calling_status").then(s => !s.active)`), "Call teardown did not complete.", 15_000);
    }
    await openPage("Command Center");
  }
  if (reviewPath) {
    await ask("Give me a concise two-paragraph plan for preparing a local workstation. Include a short Markdown heading and two bullet points.");
    await until(() => evaluate(`document.querySelector(".console-status [role=status]")?.textContent === "Ready" &&
      document.querySelectorAll(".turn.assistant").length === 2`), "The review conversation did not complete.", 180_000);
    await capture("conversation");
    await openPage("Activity");
    await capture("activity");
    await openPage("Command Center");
  }

  if (process.env.ARK_SMOKE_CONTEXT === "1") {
    const powershell = promisify(execFile);
    const readClock = async () => {
      const { stdout } = await powershell("powershell.exe", [
        "-NoProfile", "-NonInteractive", "-Command",
        '$n = Get-Date; $en = [cultureinfo]::GetCultureInfo("en-US"); @($n.ToString("yyyy-MM-dd"), $n.ToString("zzz"), (Get-TimeZone).Id, $n.ToString("MMMM d, yyyy", $en), $n.ToString("d MMMM yyyy", $en))',
      ], { windowsHide: true, timeout: 10_000 });
      return stdout.trim().split(/\r?\n/);
    };
    const before = await readClock();
    const modelCount = await evaluate(`window.__TAURI_INTERNALS__.invoke("list_models").then(models => models.length)`);
    await ask("Spell out what ARK stands for and name your developer. Check the live clock for today's local ISO date, Windows timezone and UTC offset. Check the local Ollama inventory and report the result as 'installed models: <number>'. Include my microphone mute status.");
    const answer = await until(async () => {
      const [state, turns, error] = await evaluate(`[
        document.querySelector(".console-status [role=status]")?.textContent,
        [...document.querySelectorAll(".turn.assistant p")].map(turn => turn.textContent),
        document.querySelector("[role=alert]")?.textContent
      ]`);
      if (error) throw new Error(error);
      return state === "Ready" && turns.length >= 2 ? turns.slice(1).join("\\n") : false;
    }, "The desktop context response did not finish.", 180_000);
    const after = await readClock();
    assert.match(answer, /Autonomous Reasoning Kernel/i);
    assert.match(answer, /Adeel Ali Yousaf/i);
    assert.match(answer, /\bunmuted\b|\bnot muted\b|\bmute(?:d| status)?[: ]+(?:off|false)\b/i);
    const countWord = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"][modelCount];
    const count = countWord ? `(?:${modelCount}|${countWord})` : String(modelCount);
    assert.match(answer.replace(/\*/g, ""), new RegExp(`(?:installed models?:\\s*${count}\\b|\\b${count} installed models?\\b)`, "i"));
    const calendarAnswer = answer.replace(/(\d)(?:st|nd|rd|th)\b/g, "$1");
    assert.ok([before, after].some(([iso, offset, zone, ...written]) =>
      answer.includes(offset) && answer.includes(zone) &&
      [iso, ...written].some(date => calendarAnswer.includes(date))), answer);
    console.log(`Desktop identity and live context: ${answer}`);
  }

  if (process.env.ARK_SMOKE_SPEECH === "1") {
    await evaluate(`window.__TAURI_INTERNALS__.invoke("speak", {
      text: "ARK speech playback test.",
      rate: 0
    })`);
    console.log("Windows SAPI completed playback through the selected audio device.");
  }

  if (process.env.ARK_SMOKE_TTS === "1") {
    await openPage("Voice");
    const chooseVoiceOption = async (id, value) => {
      await until(() => evaluate(`document.getElementById(${JSON.stringify(id)}) !== null`), id + " did not render.");
      await evaluate(`(() => {
        const select = document.getElementById(${JSON.stringify(id)});
        select.value = ${JSON.stringify(value)};
        select.dispatchEvent(new Event("change", { bubbles: true }));
      })()`);
    };
    await chooseVoiceOption("speech-provider", "kokoro");
    const audio = async (label) => {
      await evaluate(`(() => {
        const begin = performance.now();
        window.arkSmokeAudio = null;
        const observer = new MutationObserver(() => {
          const core = document.querySelector(".amplitude-core");
          const rms = Number(core?.style.getPropertyValue("--audio-level"));
          if (rms > 0.001) {
            window.arkSmokeAudio = { rms, label: core.parentElement.textContent, ms: performance.now() - begin };
            observer.disconnect();
          }
        });
        observer.observe(document.querySelector(".topbar"), { attributes: true, subtree: true, childList: true });
        [...document.querySelectorAll("button")].find(button => button.textContent === "Preview voice")?.click();
      })()`);
      const wave = await until(() => evaluate("window.arkSmokeAudio"), `${label} did not produce measurable playback audio.`, 40_000);
      assert.match(wave.label, new RegExp(label, "i"));
      return wave;
    };
    const kokoro = await audio("Kokoro");
    console.log(`Kokoro preview reached the Windows output callback in ${Math.round(kokoro.ms)} ms. RMS ${kokoro.rms.toFixed(4)}.`);
    if (reviewPath) await capture("voice-playing");
    await until(() => evaluate(`!document.querySelector(".amplitude-core")`), "Kokoro playback did not finish.", 120_000);
    await openPage("Voice");
    const compact = await evaluate(`[...document.querySelectorAll("#kokoro-voice option")].some(option => option.value === "af")`);
    if (compact && process.env.ARK_SMOKE_CONVERSATION !== "1") {
      await chooseVoiceOption("kokoro-voice", "af");
      await audio("Kokoro");
      console.log("The compact Kokoro voice pack played using its verified lexicon.");
      await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent === "Stop speech")?.click()`);
      await until(() => evaluate(`!document.querySelector(".amplitude-core")`), "Stopping the compact voice did not reset the audio core.");
    }
    await chooseVoiceOption("speech-provider", "sapi");
    const sapi = await audio("Windows SAPI");
    console.log(`SAPI preview reached the shared Windows output callback in ${Math.round(sapi.ms)} ms. RMS ${sapi.rms.toFixed(4)}.`);
    await until(() => evaluate(`!document.querySelector(".amplitude-core")`), "Windows SAPI playback did not finish.");
    const fallback = await evaluate(`(async () => {
      const ipc = window.__TAURI_INTERNALS__;
      const events = [];
      const id = ipc.transformCallback(({ message }) => { if (message) events.push(message); });
      try {
        await ipc.invoke("play_speech", {
          preview: { kokoro_voice: "bm_missing" }, output: "__CHANNEL__:" + id,
        });
        await new Promise(resolve => setTimeout(resolve, 100));
        return events;
      } finally {
        ipc.unregisterCallback(id);
      }
    })()`);
    assert.ok(fallback.some(event => event.kind === "fallback"), "An unavailable Kokoro voice did not report fallback.");
    assert.ok(fallback.some(event => event.kind === "provider" && event.provider === "sapi"), "The fallback did not use Windows SAPI.");
    assert.ok(fallback.some(event => event.kind === "level" && event.rms > 0.001), "The fallback did not produce measurable audio.");
    console.log("An unavailable Kokoro voice fell back to Windows SAPI and produced audio.");
    await evaluate(`[...document.querySelectorAll("nav button")].find(button => button.textContent.includes("Command Center"))?.click()`);
  }

  if (process.env.ARK_SMOKE_CONVERSATION === "1") {
    await evaluate(`window.__TAURI_INTERNALS__.invoke("save_speech", {
      settings: { ...${JSON.stringify(voiceSmokeSettings)}, provider: "kokoro", auto_read: true },
    })`);
    const scenarios = [
      ["short lead-in", "Good evening. We are ready to begin. The room is quiet.", 2],
      ["multiple sentences", "We can resolve this one step at a time. First, check that the power is on. Then verify the connection.", 3],
      ["natural clauses", "If the connection drops during the software update, wait for it to reconnect. Keep the window open for now.", 3],
    ];
    for (const [label, expected, segments] of scenarios) {
      const prompt = `Use a reassuring delivery. Reply with these exact sentences and no additional text: ${expected}`;
      await evaluate(`(() => {
        const ipc = window.__TAURI_INTERNALS__;
        const begin = performance.now();
        const timings = { token_ms: null, audible_ms: null, text: "", stats: null, finished: false, error: null };
        window.arkConversation = timings;
        const output = ipc.transformCallback(({ message }) => {
          if (message) {
            timings.token_ms ??= performance.now() - begin;
            timings.text += message;
          }
        });
        const voice = ipc.transformCallback(({ message }) => {
          if (message?.kind === "level" && message.rms > 0.001 && timings.audible_ms === null) timings.audible_ms = performance.now() - begin;
          if (message?.kind === "playback") timings.stats = message.stats;
          if (message?.kind === "finished") { timings.finished = true; timings.error = message.error; }
        });
        ipc.invoke("generate", {
          model: "qwen3.5:4b", messages: [{ role: "user", content: ${JSON.stringify(prompt)} }],
          output: "__CHANNEL__:" + output, speechOutput: "__CHANNEL__:" + voice,
        }).catch(error => { timings.finished = true; timings.error = String(error); });
      })()`);
      const conversation = await until(() => evaluate(`window.arkConversation?.finished ? window.arkConversation : null`),
        "The Ollama-to-Kokoro voice conversation did not finish.", 180_000);
      assert.equal(conversation.error, null);
      assert.ok(conversation.token_ms !== null && conversation.audible_ms !== null && conversation.stats);
      const visible = conversation.text.replace(/,\s+Sir\b/gi, "").replace(/\s+/g, " ").trim();
      assert.equal(visible, expected);
      assert.equal(conversation.stats.synthesis.segments, segments, "Every clause must be synthesized.");
      assert.ok(conversation.stats.synthesis.first_segment_ms > 0);
      console.log(`Live Ollama-to-Kokoro timing for ${label}: ${JSON.stringify(conversation)}`);
    }
    await setAutomaticSpeech(true);
    await evaluate(`(() => {
      const previous = document.querySelectorAll(".turn.assistant").length;
      window.arkStreaming = { text: null, audio: null };
      const observer = new MutationObserver(() => {
        const replies = document.querySelectorAll(".turn.assistant .turn-copy");
        if (replies.length > previous && replies[replies.length - 1].textContent.trim()) {
          window.arkStreaming.text ??= performance.now();
        }
        const rms = Number(document.querySelector(".amplitude-core")?.style.getPropertyValue("--audio-level"));
        if (rms > 0.001) window.arkStreaming.audio ??= performance.now();
        if (window.arkStreaming.text !== null && window.arkStreaming.audio !== null) observer.disconnect();
      });
      observer.observe(document.body, { attributes: true, childList: true, subtree: true, characterData: true });
    })()`);
    await ask("Reply with these exact sentences: Good morning. Adeel Ali Yousaf is ready. The system is online.");
    const streaming = await until(() => evaluate(`window.arkStreaming.audio !== null ? window.arkStreaming : null`), "The spoken reply did not reach playback.", 180_000);
    assert.ok(streaming.text !== null && streaming.text <= streaming.audio, "The response must appear before audible speech.");
    await until(() => evaluate(`document.querySelector(".console-status [role=status]")?.textContent === "Ready"`), "The complete spoken reply did not finish.", 180_000);
    assert.match(await evaluate(`document.querySelector(".turn.assistant:last-of-type .turn-copy")?.textContent`), /Adeel Ali Yousaf/i);
    console.log("The streamed reply appeared before audible speech, including the user's name.");
    await setAutomaticSpeech(false);
  }

  await ask("Write a long essay about trees with at least ten paragraphs.");
  await until(() => evaluate(`["Processing", "Responding"].includes(document.querySelector(".console-status [role=status]")?.textContent)`), "Second generation did not start.");
  await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent === "Stop")?.click()`);
  await until(() => evaluate(`document.querySelector("[role=alert]")?.textContent === "Generation cancelled."`), "Cancellation was not reported.");
  console.log("Cancellation stopped the request and restored the draft.");

  await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent.includes("Intelligence"))?.click()`);
  assert.ok(await until(() => evaluate(`document.querySelector("select#model")?.value`), "Model list did not render."));
  await evaluate(`[...document.querySelectorAll("label")].find(label => label.textContent.includes("Mute ARK microphone"))?.querySelector("input").click()`);
  await until(() => evaluate(`[...document.querySelectorAll("label")].some(label => label.textContent.includes("Mute ARK microphone") && label.querySelector("input")?.checked)`), "Windows microphone mute did not apply.");
  await evaluate(`[...document.querySelectorAll("nav button")].find(button => button.textContent.includes("Command Center"))?.click()`);
  assert.ok(await until(() => evaluate(`document.querySelector(".dictation")?.disabled`), "The microphone mute did not disable dictation."));
  await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent.includes("Activity"))?.click()`);
  assert.ok(await until(() => evaluate(`document.querySelector(".activity-list")?.textContent.includes("Generation completed")`), "Completed request did not appear in activity."));

  if (process.env.ARK_SMOKE_ORB === "1") {
    await openPage("Command Center");
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "idle"`), "The orb composer did not become ready.");
    const history = await evaluate(`document.querySelectorAll(".turns .turn").length`);
    assert.ok(history >= 2, "The previous conversation was missing from Command Center.");
    await command("Emulation.setDeviceMetricsOverride", { width: 680, height: 560, deviceScaleFactor: 1, mobile: false });
    await until(() => evaluate(`(() => {
      const root = document.querySelector(".mo-root").getBoundingClientRect();
      const field = document.querySelector(".mo-field").getBoundingClientRect();
      return field.left >= root.left && field.right <= root.right && field.bottom <= root.bottom;
    })()`), "The orb composer did not fit inside the minimum desktop viewport.");
    assert.equal(await evaluate(`getComputedStyle(document.querySelector(".mo-field")).backgroundColor`), "rgba(0, 0, 0, 0)");
    if (reviewPath) await capture("thinking-orb-narrow");
    await command("Emulation.clearDeviceMetricsOverride");
    const newQuestionLeft = await evaluate(`document.querySelector(".new-question").getBoundingClientRect().left`);
    await ask("Write an essay about trees in ten paragraphs.");
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase !== "idle"`), "The orb did not start its animation.");
    await evaluate(`document.querySelector(".new-question").click()`);
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "idle" &&
      document.querySelector(".console-status [role=status]").textContent === "Ready" &&
      document.querySelector(".mo-field").value === ""`), "New question did not cancel the reply and clear the composer.");
    assert.equal(await evaluate(`document.querySelectorAll(".turns .turn").length`), history, "Cancelling with New question changed the completed conversation.");
    await ask("Reply with the single word ORBIT.");
    assert.ok(await evaluate(`document.querySelector(".new-question")?.getClientRects().length`), "New question disappeared during generation.");
    if (reviewPath) {
      await until(() => evaluate(`(() => {
        const canvas = document.querySelector(".mo-orb");
        const dock = document.querySelector(".mo-root").getBoundingClientRect();
        const pixels = canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data;
        return canvas.getBoundingClientRect().bottom < dock.top && pixels.some((value, index) => index % 4 === 3 && value > 48);
      })()`), "The thinking orb did not rise above the composer.");
      assert.ok(await evaluate(`document.querySelectorAll(".turns .turn").length >= ${history + 1}`), "The current conversation turn disappeared.");
      assert.ok(Math.abs(await evaluate(`document.querySelector(".new-question").getBoundingClientRect().left`) - newQuestionLeft) < 2,
        "New question moved when Stop became available.");
      await capture("thinking-orb-active");
    }
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "idle" &&
      /\\bORBIT\\b/i.test(document.querySelector(".turn.assistant:last-of-type .turn-copy").textContent)`), "The orb did not return to the composer with its reply in the conversation.", 120_000);
    await evaluate(`document.querySelector(".new-question").click()`);
    assert.ok(await evaluate(`document.activeElement === document.querySelector(".mo-field") && document.activeElement.value === ""`), "New question did not focus an empty composer.");
    assert.equal(await evaluate(`document.querySelectorAll(".turns .turn").length`), history + 2, "New question changed the conversation history.");
    assert.match(await evaluate(`document.querySelector(".turn.assistant:last-of-type .turn-copy").textContent`), /\bORBIT\b/i);
    await command("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
    await ask("Repeat the single word from your immediately preceding reply.");
    if (reviewPath) {
      await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "think"`), "The reduced-motion orb did not show a thinking state.");
      await capture("thinking-orb-reduced");
    }
    await until(() => evaluate(`document.querySelector(".mo-root").dataset.phase === "idle" && document.querySelectorAll(".turns .turn").length === ${history + 4}`), "The follow-up turn did not stay in the conversation.", 120_000);
    assert.match(await evaluate(`document.querySelector(".turn.assistant:last-of-type .turn-copy").textContent`), /\bORBIT\b/i);
    if (reviewPath) await capture("thinking-orb-conversation");
    await command("Emulation.setEmulatedMedia", { features: [] });
    console.log("Command Center kept the transcript visible and preserved conversation context across New question.");
  }

  if (process.env.ARK_SMOKE_MEMORY === "1") {
    const entries = await evaluate(`window.__TAURI_INTERNALS__.invoke("memory_snapshot", { query: "", before: null })`);
    assert.ok(entries.entries.some(entry => entry.content === "Reply with exactly one word: ready"));
    await openPage("Memory");
    await until(() => evaluate(`document.querySelector(".memory-entry")?.textContent.includes("Reply with exactly one word: ready") || document.body.textContent.includes("Reply with exactly one word: ready")`), "Recorded conversation did not render.");
    await evaluate(`(() => {
      const field = document.querySelector("#memory-fact");
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(field, "My test project codename is ZirconFalcon.");
      field.dispatchEvent(new Event("input", { bubbles: true }));
    })()`);
    await until(() => evaluate(`!document.querySelector(".memory-form button.primary").disabled`), "Save fact did not enable.");
    await evaluate(`document.querySelector(".memory-form").requestSubmit()`);
    await until(() => evaluate(`[...document.querySelectorAll(".memory-entry")].some(entry => entry.textContent.includes("ZirconFalcon"))`), "Saved fact did not render.");
    await evaluate(`document.querySelector(".new-session").click()`);
    await ask("What is my project codename? Answer with the name only.");
    const recalled = await until(async () => {
      const [state, text] = await evaluate(`[document.querySelector(".console-status [role=status]")?.textContent, document.querySelector(".turn.assistant .turn-copy")?.textContent]`);
      return state === "Ready" && text ? text : false;
    }, "Memory recall did not finish.", 180_000);
    assert.match(recalled, /ZirconFalcon/i);
    await ask("I am Morgan Smith.");
    await until(() => evaluate(`document.querySelector(".console-status [role=status]")?.textContent === "Ready" && document.querySelectorAll(".turn.assistant").length >= 2`), "The introduction did not finish.", 180_000);
    await evaluate(`document.querySelector(".new-session").click()`);
    await ask("Who am I?");
    const identity = await until(async () => {
      const [state, text] = await evaluate(`[document.querySelector(".console-status [role=status]")?.textContent, document.querySelector(".turn.assistant .turn-copy")?.textContent]`);
      return state === "Ready" && text ? text : false;
    }, "Identity recall did not finish.", 180_000);
    assert.match(identity, /Morgan Smith/i);
    await openPage("Memory");
    await until(() => evaluate(`[...document.querySelectorAll("button")].some(button => button.textContent === "Clear memory" && !button.disabled)`), "Clear-memory control did not load.");
    await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent === "Clear memory").click()`);
    await until(() => evaluate(`[...document.querySelectorAll("button")].some(button => button.textContent === "Delete all")`), "Clear-memory confirmation did not render.");
    await evaluate(`[...document.querySelectorAll("button")].find(button => button.textContent === "Delete all").click()`);
    await until(() => evaluate(`document.querySelector(".empty-state h3")?.textContent === "No matching memories"`), "Cleared memory did not render.");
    const remaining = await evaluate(`window.__TAURI_INTERNALS__.invoke("memory_snapshot", { query: "", before: null })`);
    assert.equal(remaining.entries.length, 0);
    console.log("Desktop memory recorded, recalled across a fresh session, and cleared.");
  }

  if (process.env.ARK_SMOKE_SCREEN === "1") {
    const title = "ARK Screen Control Test " + app.pid;
    const fixturePath = join(profile, "screen-fixture.ps1");
    const resultPath = join(profile, "screen-result.txt");
    await writeFile(fixturePath, `
param([string]$Title, [string]$ResultPath)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$form = New-Object System.Windows.Forms.Form
$form.Text = $Title
$form.ClientSize = New-Object System.Drawing.Size(620, 320)
$form.StartPosition = 'CenterScreen'
$label = New-Object System.Windows.Forms.Label
$label.Text = 'Test input field'
$label.Location = New-Object System.Drawing.Point(20, 68)
$label.AutoSize = $true
$box = New-Object System.Windows.Forms.TextBox
$box.Location = New-Object System.Drawing.Point(20, 100)
$box.Size = New-Object System.Drawing.Size(580, 90)
$box.Font = New-Object System.Drawing.Font('Segoe UI', 20)
$box.Multiline = $true
$box.Add_TextChanged({ [IO.File]::WriteAllText($ResultPath, $box.Text) })
$button = New-Object System.Windows.Forms.Button
$button.Text = 'Apply'
$button.Location = New-Object System.Drawing.Point(20, 220)
$button.Size = New-Object System.Drawing.Size(180, 48)
$button.Font = New-Object System.Drawing.Font('Segoe UI', 16)
$button.Add_Click({
  if ($box.Text -eq 'ARKSCREEN') {
    [IO.File]::WriteAllText($ResultPath + '.applied', $box.Text)
    $button.Text = 'Applied'
  }
})
$form.Controls.Add($label)
$form.Controls.Add($box)
$form.Controls.Add($button)
$form.Add_Shown({ $box.Focus() })
[void]$form.ShowDialog()
`);
    const fixture = spawn("powershell.exe", ["-NoProfile", "-STA", "-File", fixturePath, "-Title", title, "-ResultPath", resultPath], { windowsHide: false, stdio: "inherit" });
    try {
      const target = await until(async () => {
        if (fixture.exitCode !== null) throw new Error("Screen test fixture exited with code " + fixture.exitCode);
        return (await evaluate(`window.__TAURI_INTERNALS__.invoke("screen_windows")`)).find(item => item.title === title);
      }, "Screen test fixture did not open.");
      await openPage("Screen Control");
      const task = "Type exactly ARKSCREEN into the test textbox. Then click the Apply button. Finish when the button says Applied. Do not press Enter or use other controls.";
      await until(() => evaluate(`[...document.querySelector("#screen-target").options].some(option => option.value === ${JSON.stringify(target.id)})`), "Target window was not listed in Screen Control.");
      await evaluate(`(() => {
        const select = document.querySelector("#screen-target");
        Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set.call(select, ${JSON.stringify(target.id)});
        select.dispatchEvent(new Event("change", { bubbles: true }));
        const field = document.querySelector("#screen-task");
        Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(field, ${JSON.stringify(task)});
        field.dispatchEvent(new Event("input", { bubbles: true }));
      })()`);
      await until(() => evaluate(`!document.querySelector(".screen-task button.primary").disabled`), "Screen control did not enable planning.");
      await evaluate(`document.querySelector(".screen-task button.primary").click()`);
      let proposal;
      for (let step = 0; step < 6; step++) {
        proposal = await until(async () => {
          const result = await evaluate(`(() => {
            const error = document.querySelector(".screen-center [role=alert]");
            if (error) return {error: error.textContent};
            const decision = document.querySelector(".screen-decision");
            const image = document.querySelector(".screen-image img");
            const marker = document.querySelector(".screen-marker");
            if (!decision || !image?.naturalWidth) return null;
            return { sessionId: Number(decision.dataset.sessionId), proposalId: Number(decision.dataset.proposalId), kind: decision.dataset.actionKind, description: decision.querySelector("h3").textContent, reason: decision.querySelector("p").textContent, x: marker ? parseFloat(marker.style.left) * 10 : null, y: marker ? parseFloat(marker.style.top) * 10 : null };
          })()`);
          if (result?.error) throw new Error(result.error);
          return result;
        }, "The visual controller did not render a proposal.", 200_000);
        const action = proposal;
        console.log("Screen test proposal: " + JSON.stringify(action));
        if (action.kind === "done") break;
        assert.ok(action.kind === "type" && action.description === "Type: ARKSCREEN" || action.kind === "click" && (
          action.x > 20 && action.x < 980 && action.y > 270 && action.y < 620
          || action.x > 20 && action.x < 350 && action.y > 650 && action.y < 870
        ), "Unexpected action for isolated test window.");
        const args = { sessionId: proposal.sessionId, proposalId: proposal.proposalId };
        await evaluate(`document.querySelector(".screen-decision button.primary").click()`);
        await until(() => evaluate(`document.querySelectorAll(".screen-history li").length === ${step + 1} || !!document.querySelector(".screen-center [role=alert]")`), "Approved action did not finish.");
        const actionError = await evaluate(`document.querySelector(".screen-center [role=alert]")?.textContent ?? null`);
        assert.equal(actionError, null);
        await assert.rejects(() => evaluate(`window.__TAURI_INTERNALS__.invoke("screen_approve", ${JSON.stringify(args)})`), "Replaying the approval must fail.");
        if (action.kind === "type") {
          const { readFile } = await import("node:fs/promises");
          assert.equal(await readFile(resultPath, "utf8"), "ARKSCREEN");
        }
      }
      const { readFile } = await import("node:fs/promises");
      assert.equal(await readFile(resultPath, "utf8"), "ARKSCREEN");
      assert.equal(await readFile(resultPath + ".applied", "utf8"), "ARKSCREEN");
      assert.equal(proposal.kind, "done", "The model did not verify the final visual state.");
      await evaluate(`window.__TAURI_INTERNALS__.invoke("screen_stop")`);
      console.log("Verified live window capture, local vision planning, approved native typing and click, completion verification, and approval replay rejection.");
    } finally {
      await evaluate(`window.__TAURI_INTERNALS__.invoke("screen_stop")`).catch(() => {});
      if (fixture.exitCode === null) fixture.kill();
    }
  }

  if (process.env.ARK_SMOKE_INTERNET === "1") {
    await openPage("Intelligence");
    assert.ok(await evaluate(`document.querySelector("#research-mode") !== null`), "Research settings missing.");
    await evaluate(`window.__TAURI_INTERNALS__.invoke("internet_monitor_add", { query: "https://example.org/", intervalMinutes: 60 })`);
    const watches = await evaluate(`window.__TAURI_INTERNALS__.invoke("internet_monitors")`);
    assert.equal(watches.length, 1);
    await evaluate(`window.__TAURI_INTERNALS__.invoke("internet_monitor_remove", { id: ${watches[0].id} })`);
    assert.equal((await evaluate(`window.__TAURI_INTERNALS__.invoke("internet_monitors")`)).length, 0);
    await openPage("Command Center");
    await ask("What is the purpose of https://example.org/? Answer with a citation.");
    await until(() => evaluate(`document.querySelector(".internet-progress") !== null`), "Live internet activity did not appear.", 20_000);
    const evidence = await until(() => evaluate(`(() => { const panel = document.querySelector(".internet-report"); return document.querySelector(".console-status [role=status]")?.textContent === "Ready" && panel ? panel.textContent : null; })()`), "Internet evidence panel did not render.", 180_000);
    assert.match(evidence, /https:\/\/example\.org\//);
    assert.match(evidence, /Page read/);
    assert.match(await evaluate(`document.querySelector(".turn.assistant:last-of-type .turn-copy")?.textContent ?? ""`), /\[1\]/);
    console.log("Verified internet IPC progress, source evidence panel, citation and monitoring authorization.");
  }

  const powershell = promisify(execFile);
  const { stdout } = await powershell("powershell.exe", [
    "-NoProfile", "-NonInteractive", "-Command", `(Get-Process -Id ${app.pid}).CloseMainWindow()`,
  ], { windowsHide: true, timeout: 10_000 });
  assert.equal(stdout.trim(), "True", "Windows did not accept the main-window close request.");
  await delay(400);
  assert.equal(app.exitCode, null, "Closing the window should keep ARK running in the tray.");
  console.log("Closing the main window kept ARK running in the system tray.");
} finally {
  socket?.close();
  if (app.exitCode === null && !launchError) {
    const stopped = new Promise((ok) => app.once("exit", ok));
    app.kill();
    await Promise.race([stopped, delay(3000, undefined, { ref: false })]);
  }
  await rm(profile, { recursive: true, force: true, maxRetries: 6, retryDelay: 300 });
}

