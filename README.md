# Airnxy â€” Skydive HUD

Desktop AI copilot overlay (`Airnxy`, app name **Skydive HUD**): a Tauri (Rust) + React/TypeScript desktop app with a three-crate brain â€” `copilot-brain` (agent + tools + GitHub auth + safeguards), `vision-router` (screen grounding via OpenRouter), and `os-engine` (UI-tree capture, actuation, and a kill-switch) â€” plus a sleek HUD/overlay UI.

## âœ¨ Features

- Agent core with tool execution and safety safeguards (`copilot-brain`)
- Vision router for UI grounding (`vision-router`, OpenRouter)
- OS engine: screen capture, UI tree, actuator, kill-switch (`os-engine`)
- HUD + overlay windows (`index.html`, `overlay.html`)
- CI pipeline (`.github/workflows/ci.yml`)

## ðŸ› ï¸ Tech Stack

- **Desktop:** Tauri 2 (Rust crates)
- **Frontend:** React 19 + TypeScript + Vite + Tailwind CSS 4, Lucide icons

## ðŸš€ Setup Guide

### Prerequisites

- Node.js 18+
- Rust (stable) via [rustup](https://rustup.rs)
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
