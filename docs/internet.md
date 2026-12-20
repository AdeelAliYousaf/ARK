# Internet intelligence

ARK's Rust conversation runtime can retrieve current public information using a local SearXNG endpoint or the optional DuckDuckGo HTML provider. Search and page extraction share the conversation's cancellation and deadline. All inference continues to use the selected local Ollama model.

## Setup

No extra service is required for direct public URLs or the optional search fallback. Rebuild and start ARK with `npm.cmd run tauri dev`. The **Intelligence** page exposes a session privacy switch, a research mode selector, and monitoring controls. The expandable evidence panel beside a generated reply contains numbered sources, source URLs, extraction status, the reported publication date when parseable, retrieval time, and diagnostics.

For a self-hosted search provider, use Ubuntu under WSL2. The optional installer creates a Python virtual environment in the WSL user's home directory. Install the prerequisite packages from Ubuntu if they are missing (`git`, `python3-venv`, `build-essential`, and the Python development headers). Run these commands from the ARK directory in your WSL shell:

```bash
bash scripts/setup-searxng.sh install
bash scripts/setup-searxng.sh start
```

Start runs in the foreground, bound to loopback. Stop it with Ctrl+C. The installer retains the existing clone and settings on repeat runs. It generates a secret locally. It does not demand Docker, a remote worker, Valkey, or an external account. Follow the upstream [SearXNG installation details](https://docs.searxng.org/admin/installation-searxng.html) for troubleshooting Python dependencies.

Open Intelligence to see ARK's resolved configuration path. Add or edit the following `internet` section of the existing JSON configuration and restart ARK. With WSL localhost forwarding enabled, Windows can use the loopback endpoint shown here.

```json
{
  "internet": {
    "enabled": true,
    "mode": "auto",
    "searxng_url": "http://127.0.0.1:8888",
    "duckduckgo_fallback": true,
    "timeout_seconds": 35,
    "cache_seconds": 300
  }
}
```

The example is a section of the normal ARK configuration. Existing configuration files without it receive default settings. To disable the fallback and use local search exclusively, set `duckduckgo_fallback` to `false`. Set `enabled` to `false` to disable internet chat and monitoring globally. Set `cache_seconds` to zero to disable reuse of temporary evidence. The session chat switch takes effect without changing the configuration file. Voice dictation shares desktop chat retrieval. Phone call context does not disclose caller audio to search providers.

## Retrieval and evidence

Freshness indicators and an explicit URL trigger pre-retrieval before response generation. Ambiguous factual questions may trigger the validated `web_research` function on tool-capable local models. Models without function calling can make a bounded JSON classification for ambiguous fact requests. Ordinary creative, calculation, identity and native clock requests use local context. Explicit manual modes override automatic research selection for eligible questions. A short follow-up that refers back to a previous research topic can reuse the prior public query in the same conversation.

Instant opens up to two sources, Balanced up to four and Deep up to six. Deep can run an additional primary-source-oriented query. Page reads run with at most two concurrent requests. The engine deduplicates URLs and identical extracted evidence, prefers independent domains, ranks by extraction status and query relevance, and selects context-sized excerpts for synthesis. It keeps search snippets distinguishable from opened pages. Source IDs refer to actual evidence records. Local model instructions require citations, qualification of conflicting information, and disclosure of retrieval failures. Citation IDs in the visual panel come from Rust, while the model's claim attribution remains probabilistic.

The engine uses pooled Reqwest connections with Rustls, short connection/request timeouts, a 1.5 MB response limit, bounded redirects, and HTML parsing with Scraper. Pages must pass a conservative robots.txt check. Unsupported content, invalid redirects, HTTP errors and unavailable crawling policies produce diagnostics. Search providers can rate-limit or restrict automation. ARK reports empty or blocked retrieval and does not bypass the restriction.

Research reports are held in an in-process, bounded, exact-query cache. Retrieval timestamps are retained on cache hits. Expired entries are removed before reuse. A separate temporary page validator cache uses ETag and Last-Modified for conditional HTTP requests to the matching URL and refreshes the retrieval timestamp only after successful revalidation. Retrieved page text and research responses are excluded from ARK's durable episode memory. Saved facts and ordinary chat continue through the existing FTS memory system.

## Authorize monitoring

In Intelligence, enter a public URL or topic and select a check interval from 15 minutes through one week. **Authorize monitoring** persists that particular query and interval in the local SQLite database. Up to twelve monitors are allowed. A monitor establishes a baseline from fresh extracted evidence and stores a SHA-256 digest, check timestamp and change count. A changed digest updates the visible status and last-change timestamp. Repeated identical evidence does not increment the change count. Failed checks retry after 15 minutes.

Monitoring runs once per minute while ARK is open, starts at most one due check per tick, pauses when memory or internet configuration is disabled, and cancels pending retrieval as a foreground desktop action starts. **Stop monitoring** removes the selected monitor and cancels the active background operation through the normal desktop action boundary. The visible Intelligence panel refreshes the saved status every 30 seconds. These are evidence-change notifications; dynamic page changes or changes in returned source sets can produce a change even when the underlying topic has not materially changed.

## Security and privacy

- The public HTTP client accepts HTTP and HTTPS URLs on their default ports and disallows embedded credentials. It rejects non-public numeric addresses, checks all resolved addresses in the custom DNS resolver before the connection, disables system HTTP proxies, and revalidates each redirect. The local SearXNG JSON client is separate and accepts only a configured numeric loopback endpoint with redirects disabled.
- External retrieval is read-only. The model receives a function with no arguments, and the query comes from the current user message rather than from retrieved content, stored memory, or model-generated strings. Basic secret-pattern and private-URL checks block some sensitive queries. Queries can still contain personal information, so use the chat privacy switch for private conversation. Search operators and sites necessarily receive requests.
- The HTTP client has no authenticated browser session or cookie store. HTML markup is never executed, source text is escaped in React, and the model sees retrieved data as a bounded, explicitly untrusted payload. The application continues to remove remote images and links from model-generated Markdown. The model cannot invoke external writes, shell commands, purchases, account changes, or messaging through the internet tool.
- The in-process cache stores at most 32 research reports and never expires later than the configured TTL. The monitor database stores owner-entered queries and digest metadata, with no arbitrary webpage archive. Disabling the memory setting pauses monitoring. Monitor records are removed through their individual stop controls.
- On Windows the engine checks available physical RAM before retrieval, reduces concurrent operation count to one below 1.5 GiB available, and refuses new research below 512 MiB available. Ordinary retrieval does not use the GPU. Under load the existing local model and voice runner retain their established options.

## Verification and limitations

```powershell
cargo test -p ark-core --locked
cargo test -p ark-core internet::tests::live_public_page -- --ignored --nocapture
cargo test -p ark-core internet::tests::live_search -- --ignored --nocapture
cargo test -p ark-core live_internet_answer -- --ignored --nocapture
```

The HTTP and search implementation is operational. The live provider is subject to upstream availability. The SearXNG JSON protocol has a deterministic loopback fixture; the optional WSL setup script is syntax-checked separately. The native WebView2 smoke test verified progress IPC, a live source panel, a citation and monitor add/remove commands. An independently hardened dynamic browser, authenticated browser sessions, automated downloads, PDF/document extraction, claim-by-claim contradiction verification, durable verified external knowledge and hardware-wide profiling remain outside this implementation. Existing Screen Control can operate a locally selected browser using its established single-action owner approval flow. No browser automation dependency was installed.
