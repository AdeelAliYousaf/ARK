# Roadmap

| Phase | Scope and acceptance |
|---|---|
| 1. Foundation | Windows launch and tray, typed configuration, local streaming with cancellation, real model discovery and capability reporting |
| 2. Voice | Prove push-to-talk, English and Urdu recognition with verified coverage, local synthesis, interruption, and measured latency. Evaluate wake word and hands-free audio after the push-to-talk path works. |
| 3. Windows | Allowlisted native tools, typed permissions, semantic inspection, on-demand capture with exclusions and a visible indicator, and DPI-aware overlay |
| 4. Calling | Configure a private Asterisk host and an authorized Linphone endpoint. Verify a real call, bidirectional audio, call policies, and separate locked-screen iOS and Android acceptance. |
| 5. Memory and events | Owner-approved SQLite memory, deterministic scheduling, event integrations, scoped MCP, and verified trigger-to-call execution |
| 6. Release | Collect hardware benchmarks, finish security and recovery testing, and produce signed Windows installers |

Each item requires a working entry point, controlled failure behavior, and the relevant observable acceptance result.
