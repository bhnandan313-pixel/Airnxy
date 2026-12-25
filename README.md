# Airnxy (`com.airnxy.desktop` / Skydive HUD)

**Airnxy** (desktop HUD codename **Skydive**) is a local-first Windows AI desktop agent built with **Tauri v2**, **Rust**, and **React 19**. It combines an agent-native **3-tier perception engine** (Chromium CDP/MCP via `agent-browser`, Windows UI Automation via `os-engine`, and 2× zoom Vision fallback via `vision-router`) with deterministic Rust safeguards, a hardware kill switch, and a resilient multi-provider LLM cascade.

---

## Key Capabilities

1. **3-Tier Perception Engine**
   - **Tier 1 (`Browser`):** Vercel Labs `agent-browser mcp` stdio sidecar reading deterministic interactive accessibility trees (`@e1`, `@e2`, …) with DPI-safe DOM-to-overlay badge projection.
   - **Tier 2 (`Copilot` / Native UIA):** RAM-only Windows `IUIAutomation` tree walker with apartment-aware RAII COM initialization, automatic HUD self-PID exclusion, and semantic pattern execution (`Invoke`, `Toggle`, `SelectionItem`, `Value`).
   - **Tier 3 (`VisionFallback`):** Local-first **Ollama** (`qwen3.5:4b`, `think: false`, 768px PNG downscaling, 250 ms `/api/tags` preflight) with 2× zoom crop refinement and automatic fallback to cloud Vision (`vision-router` → GitHub Copilot / OpenRouter Free → Paid) when semantic trees are sparse (`< 3` UIA nodes).
   - **Hybrid Engine (`Hybrid`):** Seamless mid-run promotion across browser and native desktop workflows.

2. **Deterministic Defense-in-Depth**
   - **Guide vs. Act Mode Isolation:** Guide Mode omits mutative tool schemas and hard-blocks all desktop/browser mutations in compiled Rust.
   - **Tier-1 URL & Argument Policy:** Enforces `http(s)`-only schemes, blocks sensitive banking and password-vault domains, supports `AIRNXY_ALLOWED_DOMAINS`, rejects `--` CLI flag smuggling, and redacts credentials/tokens from error messages.
   - **Tier-2 Human-in-the-Loop Approvals:** Highlights risky clicks (`Delete`, `Pay`, `Submit`), sensitive inputs, dangerous hotkeys, terminal `Enter`, and `agent-browser --confirm-actions` gates on the overlay while awaiting explicit HUD confirmation.
   - **Fail-Closed Hardware Kill Switch:** Dedicated OS input hook (`Esc × 2` within 1000 ms, manual cursor override, or manual stop) with RAII modifier key release (`ModifierGuard`) and automatic sidecar teardown.

3. **Resilient Multi-Provider Cascade (`llm-providers`)**
   - Supports **GitHub Copilot** (RFC 8628 OAuth Device Flow), **OpenRouter** (with automatic `openrouter/free` fallback on `402`), **Google Gemini**, **Anthropic Claude**, **OpenCode Zen**, and **OpenCode Local** (`opencode serve`), storing secrets in the native OS Credential Manager (`keyring` v3).

---

## Prerequisites

- **Node.js 22+** and `npm`
- **Rust stable** (`rustup`, `clippy`, `rustfmt`) + **Visual Studio 2022 C++ Build Tools** (on Windows)
- Optional browser sidecar:
  ```bash
  npm install -g agent-browser
  agent-browser install
  ```

---

## Development & Verification

```bash
# Install frontend dependencies
npm ci

# Typecheck, unit-test, and build frontend
npm run typecheck
npm test
npm run build

# Format, lint, and test Rust workspace
cd src-tauri
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets

# Run in development mode
cd ..
npm run tauri dev

# Verify full Tauri build (without installer packaging)
npx tauri build --no-bundle
```
