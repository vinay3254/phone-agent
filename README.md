# `phone-agent` — AI Agent Harness for Android Phones (Rust + ADB)

A production-ready Rust CLI and Axum HTTP backend for autonomous AI-driven Android phone automation over ADB.

## Features
- **ADB Device Driver** (`src/adb.rs`): Device discovery, screen metrics, `uiautomator` XML UI tree dumping, PNG screenshots, tap, swipe, escaped text input, keyevents, and app launching.
- **UI Tree Parser & Compact Grounding** (`src/ui_tree.rs`): Extracts interactive Android nodes with bounds, center coordinates, resource IDs, and semantic flags.
- **In-Process ML Node Ranker & Loop Detector** (`src/ml_grounding.rs`): Character trigram cosine similarity + token overlap + interactiveness priors for `tap_query` grounding, plus screen-fingerprint loop detection.
- **OpenAI-Compatible LLM/VLM Client** (`src/llm.rs`): Works with local Ollama (`http://localhost:11434/v1`), OpenAI, vLLM, or any OpenAI-compatible API, with optional vision (`--vision`) screenshot attachment.
- **Safety Policy Engine** (`src/safety.rs`): Blocks restricted packages and sensitive UI actions (payments, uninstall, factory reset) unless `--allow-sensitive` is explicitly passed.
- **JSONL Trace Logging** (`src/harness.rs`): Every run writes step-by-step observations, thoughts, actions, and outcomes to `traces/run-<uuid>.jsonl`.
- **HTTP API Server** (`src/server.rs`): `GET /health`, `GET /devices`, `GET /screen`, `POST /run`.

## Quick Start

```bash
cd /home/vinay/phone-agent

# 1. Check ADB & LLM endpoint connectivity
cargo run -- doctor

# 2. Inspect current phone UI tree
cargo run -- inspect

# 3. Test ML UI node matching
cargo run -- match "Wi-Fi"

# 4. Run an autonomous goal (using local Ollama by default)
cargo run -- run "Open Settings and go to Network & internet"

# 5. Start the HTTP backend server
cargo run -- serve --host 127.0.0.1 --port 8787
```

## Configuration (Environment Variables)
- `PHONE_AGENT_API_BASE` (default: `http://localhost:11434/v1`)
- `PHONE_AGENT_API_KEY` (optional)
- `PHONE_AGENT_MODEL` (default: `qwen2.5:7b`)
- `ANDROID_SERIAL` (optional ADB device serial)
