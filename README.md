# Airnxy â€” Skydive HUD

Desktop AI copilot overlay (`Airnxy`, app name **Skydive HUD**): a Tauri (Rust) + React/TypeScript desktop app with a three-crate brain â€” `copilot-brain` (agent + tools + GitHub auth + safeguards), `vision-router` (screen grounding via OpenRouter), and `os-engine` (UI-tree capture, actuation, and a kill-switch) â€” plus a sleek HUD/overlay UI.

## âœ¨ Features

- Agent core with tool execution and safety safeguards (`copilot-brain`)
- Vision router for UI grounding (`vision-router`, OpenRouter)
- OS engine: screen capture, UI tree, actuator, kill-switch (`os-engine`)
- Chromium browser automation through an `agent-browser mcp` sidecar, with browser action approvals and local saved-credential support
- HUD + overlay windows (`index.html`, `overlay.html`)
- CI pipeline (`.github/workflows/ci.yml`)

## ðŸ› ï¸ Tech Stack

- **Desktop:** Tauri 2 (Rust crates)
- **Frontend:** React 19 + TypeScript + Vite + Tailwind CSS 4, Lucide icons

## ðŸš€ Setup Guide

### Prerequisites

- Node.js 22+ (required by the `agent-browser` CLI)
- Rust (stable) via [rustup](https://rustup.rs)
- `agent-browser` installed globally (`npm install -g agent-browser`) for Chromium CDP automation
- Platform Tauri dependencies (on Windows: Microsoft Edge WebView2 â€” usually preinstalled; see Tauri docs for your OS)

### Run locally

```powershell
git clone https://github.com/bhnandan313-pixel/Airnxy.git
cd Airnxy
Copy-Item .env.example .env   # fill in your API keys (e.g. OpenRouter) â€” never commit real keys
npm install
npm run tauri dev
```

This starts the Vite frontend and launches the Tauri desktop app with live reload.

### Browser sidecar

Install the sidecar binary globally with `npm install -g agent-browser`. Airnxy
starts `agent-browser mcp` only when a Chromium browser is detected. Auto-connect
requires Chrome's remote debugging to be enabled; Airnxy attaches to the
currently active tab and keeps using that tab. Override the executable with
`AIRNXY_AGENT_BROWSER_BINARY` if it is not on `PATH`.
Browser navigation defaults to the existing HUD approval prompt; customize
confirmed action categories (such as `navigate`, `click`, or `fill`) with
`AIRNXY_AGENT_BROWSER_CONFIRM_ACTIONS`.
`agent-browser` does not permit `--allowed-domains` while attaching through
CDP/auto-connect, so setting `AIRNXY_AGENT_BROWSER_ALLOWED_DOMAINS` makes
Airnxy fail over to native UI Automation and vision instead of weakening that
restriction.

To use saved site credentials, configure a profile with the `agent-browser auth`
CLI outside Airnxy (use `--password-stdin` rather than a password argument).
Then request `browser_auth_login` with that profile's name. It only fills saved
credentials on the current page, validates the page origin, and never returns
credentials to the model.

### Web-only frontend (no desktop shell)

```powershell
npm run dev        # Vite dev server
npm run build      # tsc && vite build
npm run preview
```

### Checks

```powershell
npm test           # vitest run (frontend tests)
cargo test --manifest-path src-tauri\Cargo.toml   # Rust crates
```

## ðŸ“ Project Structure

```
index.html                 # Main HUD window
overlay.html               # Overlay window
src/                       # React frontend
src-tauri/
â”œâ”€â”€ src/                   # Tauri app commands/events/lib
â”œâ”€â”€ capabilities/          # Tauri permissions
â””â”€â”€ crates/
    â”œâ”€â”€ copilot-brain/     # Agent, tools, GitHub auth, safeguards
    â”œâ”€â”€ vision-router/     # Screen grounding (OpenRouter)
    â””â”€â”€ os-engine/         # UI tree, capture, actuator, kill-switch
```

---

*Made by [Nandan B H](https://github.com/bhnandan313-pixel)*
