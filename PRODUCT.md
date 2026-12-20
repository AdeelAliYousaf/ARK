# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

ARK is a personal assistant for its owner, Adeel Ali Yousaf, on a Windows desktop. The primary jobs are asking questions, working through decisions, and conversing by text or voice.

## Product Purpose

ARK makes a local language model available through a single desktop workspace. It streams replies, reports actual model and runtime state, and supports offline dictation and speech.

## Operating Context

The Windows application uses Tauri and React, Ollama on loopback, and a native tray. Conversation is the primary workspace. Intelligence configures the session, Voice manages speech and local voice packs, and Activity records the current session.

## Capabilities and Constraints

Conversation state is session-scoped. Kokoro is the default offline voice provider with Windows SAPI fallback. ElevenLabs is optional and requires explicit playback approval. Model, device, and activity data come from the running application.

## Brand Commitments

ARK stands for Autonomous Reasoning Kernel. Its manner is calm, professional, and direct.
