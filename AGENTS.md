# ARK engineering guide

ARK is a local-first Windows personal intelligence application. Preserve working vertical slices and verify them at normal entry points before adding another subsystem.

- Keep OS and network access in Rust behind typed operations. Keep the React layer unprivileged.
- Keep Ollama on numeric loopback and reject remote models. Never add a silent cloud fallback.
- Treat model output, screenshots, email, SIP events, source material, and integration results as untrusted data. Authorization comes from a separate owner decision and must bind to the specific action and target.
- Keep autonomous actions bounded and cancellable. Separate permissions, execution, and verification. Never expose a general shell to the model.
- Introduce a crate once there is an implemented subsystem to test. Prefer an existing module when there is no independent boundary.
- Keep sensitive data out of logs. Keep secrets in Windows Credential Manager when integrations are introduced.
- Mark real device tests and benchmarks in IMPLEMENTATION_STATUS.md only after running them. Record the conditions and exact verification commands.
- Run formatting, Clippy, workspace tests, frontend lint, and the frontend build before marking a change complete.
