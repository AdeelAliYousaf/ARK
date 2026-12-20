# Desktop workspace

Operate mode. The desktop owner uses ARK for short questions, ongoing conversations, and hands-free turns. System settings and session events are one navigation step away.

## Direction contract

**Thesis.** ARK is an instrument for thinking and talking. The conversation and composer lead, with a recognizable listening and speaking state.

**Visual world.** Use warm porcelain work surfaces, a midnight-blue rail, precise hairlines, Manrope typography, and burnt orange for actions. An optical aperture is the signature image.

**Story.** Start with a message, a suggested prompt, or dictation. Follow the reply and its live audio state. Inspect the active model or adjust the voice without ending the conversation.

**First viewport.** A dark navigation rail frames a pale command center. The opening pairs the working prompt shortcuts with an aperture study. The message composer stays at the foot of the workspace.

**Form.** Code-led desktop workspace with conventional controls and responsive layout. Seed none (unavailable).

**Finish.** Visual review, native workflow verification, and durable design notes close the build.

## Artwork

`src/assets/ark-core.jpg` was generated for ARK with OpenAI ImageGen. The subject is a machined optical aperture in titanium, dark glass, and translucent orange. The shipped file is a resized JPEG.

## Thinking Orb

Command Center opens with the composer beneath the conversation. When a question is sent, the orb rises from the composer into the space reserved for the next reply. ARK buffers incoming text and reveals the finished reply in the transcript after the orb settles. With reduced motion, the orb fades into the reply area. **New question** stays visible and clears the draft while keeping the conversation. It also cancels a pending reply. **New session** in the sidebar clears the conversation. **Stop** or `Escape` cancels a running reply and keeps the draft for a retry.

Reusable shadcn-style components live in `src/components/ui`. This directory matches the `@/components/ui` alias used by generated imports and gives the shadcn CLI a predictable place to add primitives. `src/index.css` contains the Tailwind 4 imports and shared animation keyframes. `src/App.css` still styles the desktop workspace, and the orb's own styles live alongside its component. Tailwind Preflight is omitted to preserve ARK's existing base styles.

ARK already includes the Vite plugin, Tailwind 4, and TypeScript. To initialize the full shadcn CLI configuration for future generated components, run `npx shadcn@latest init` from the project root and use `src/index.css` for the CSS entry and `@/components/ui` for UI components. In a different Vite project, install `tailwindcss`, `@tailwindcss/vite`, and `tw-animate-css` as development dependencies, register `tailwindcss()` in Vite, and configure `@/*` to resolve to `src/*` in both Vite and TypeScript. For a JavaScript project moving to TypeScript, add `typescript`, `@types/react`, and `@types/react-dom` and configure `jsx` as `react-jsx`. [shadcn Vite setup](https://ui.shadcn.com/docs/installation/vite) · [Tailwind Vite setup](https://tailwindcss.com/docs/installation/using-vite)

Build the debug executable, set `ARK_SMOKE_ORB=1`, and run `node tests/desktop-smoke.mjs` to check a live local reply, cancellation, a follow-up after **New question**, and a 680 × 560 viewport. Set `ARK_SMOKE_SCREENSHOT_DIR` to capture the Command Center layout and orb animation.
