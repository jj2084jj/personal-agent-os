<p align="center">
  <img src="docs/screenshots/logo.svg" alt="Personal Agent OS" width="88" />
</p>

<h1 align="center">Personal Agent OS (PAO)</h1>

<p align="center">
  <strong>Control Claude Code, Antigravity (<code>agy</code>), and Codex CLI on your Mac from Desktop &amp; iPhone — with event-sourced state, OS sandboxing, Noise IK E2E encryption, AI Office, and guarded browser automation.</strong>
</p>

<p align="center">
  <a href="#screenshots">screenshots</a> ·
  <a href="#architecture">architecture</a> ·
  <a href="#security--policy-model">security</a> ·
  <a href="#project-structure">structure</a> ·
  <a href="#quick-start">quick start</a> ·
  <a href="#testing--documentation">docs</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/rust-edition%202024-666666?labelColor=2b2d31&logo=rust&logoColor=white" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20iOS-666666?labelColor=2b2d31&logo=apple&logoColor=white" alt="macOS and iOS" />
  <img src="https://img.shields.io/badge/UI-GPUI-5b8def?labelColor=2b2d31" alt="GPUI Native UI" />
  <img src="https://img.shields.io/badge/relay-Noise%20IK%20E2E-3fb950?labelColor=2b2d31" alt="Noise IK E2E Encryption" />
  <img src="https://img.shields.io/badge/state-SQLite%20Event%20Log-666666?labelColor=2b2d31&logo=sqlite&logoColor=white" alt="SQLite Event Log" />
  <a href="https://github.com/jj2084jj/personal-agent-os/stargazers"><img src="https://img.shields.io/github/stars/jj2084jj/personal-agent-os?labelColor=2b2d31&color=666666&logo=github" alt="GitHub stars" /></a>
</p>

---

<p align="center">
  <img src="docs/screenshots/desktop-chat-approval.png" alt="Personal Agent OS Desktop UI with Live High-Risk Approval Gate" width="74%" />
  <img src="docs/screenshots/mobile-chat.png" alt="Personal Agent OS Mobile Responsive UI with Live Approval Card" width="24%" />
</p>

- **Multi-Runtime & `Auto` Routing (`ADR-028`, `ADR-029`):** Orchestrate Claude Code, Antigravity (`agy`), Codex CLI, and Direct API profiles under one Host daemon, with in-session switching, quota probing, and automatic external HTTP MCP injection (`~/.pao/mcp_servers.json`).
- **Fail-Closed Policy & 1-Time `action_hash` Approval (`ORCH-20`, `D-030`):** Unconditionally blocks `PAO_HOME`, `~/.ssh`, Keychains, browser cookies, and shell/autostart tampering while enforcing SHA-256 `action_hash` confirmation for external publishing (`blog_publish`), `sudo`, `rm -rf`, destructive `git`, `brew`, and unsafe `pkg_install`.
- **Offline-Resilient SQLite Host (`events.db` & `memory.db`):** The Mac Host owns all task state in append-only SQLite WAL logs. Close the Desktop UI or roam between Wi-Fi and cellular on iPhone; reconnects replay missed events by `seq` and deduplicate commands by `cmd_id`.
- **Zero-Knowledge Noise IK Relay & Scoped Device Grants (`ADR-018`, `ADR-019`, `ORCH-15`, `ORCH-19`):** Remote clients pair via 5-minute single-use invites (`pao-host pair`), connect over `Noise_IK_25519_ChaChaPoly_BLAKE2s`, and receive ephemeral per-connection tokens gated by explicit `office_access` and opt-in `local_cli_control`.
- **Guarded Browser Automation, Live View & File Uploads (`ADR-005`, `ADR-032`):** Fixed `ego-browser` templates handle navigation, origin-verified `browser_login` (`vault.enc`), workspace-confined `browser_upload_file` (`setInputFiles` / `filechooser` with zero OS dialogs), and 3–5 FPS view-only Browser Live View.
- **AI Office, Employees & Native GPUI + Streaming Media Upload (`ADR-025`, `ADR-027`, `ADR-031`):** Manage room task boards, Cron AI employees, and isolated `git worktree` DAG workflows from one `AppFacade`-decoupled GPUI UI (macOS + iOS UIKit `UITextView` / `PHPickerViewController`) with 64 KiB streaming uploads authorized via `Query::MediaUploadGrant`.

---

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-ai-office.png" alt="AI Office Rooms, Pinned Employees and Pending Review Banner" /><br/>
      <sub><b>AI Office</b> — Room boards, pixel desk avatars, pinned Cron employees, and review alerts</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-browser-view-live.png" alt="Live View-Only Browser Stream" /><br/>
      <sub><b>Browser Live View</b> — 3–5 FPS view-only stream without saving frames or sending them to LLMs</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-artifacts.png" alt="Workspace-Confined Artifact Viewer" /><br/>
      <sub><b>Workspace Artifacts</b> — Preview files and browser screenshots generated in the active session workspace</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-admin-stats.png" alt="Owner Console Telemetry and Cost Stats" /><br/>
      <sub><b>Owner Console: Telemetry &amp; Stats</b> — Task success rate, tool runs, human approvals, denials, and cost</sub>
    </td>
  </tr>
</table>

<details>
  <summary>More views: DAG Workflows Monitor &amp; Mobile Browser Live View</summary>
  <br/>
  <table>
    <tr>
      <td align="center" width="70%">
        <img src="docs/screenshots/desktop-admin-workflows.png" alt="Multi-Agent DAG Workflows" /><br/>
        <sub><b>Admin: DAG Workflows</b> — Real-time step status across isolated <code>git worktree</code> parallel tasks</sub>
      </td>
      <td align="center" width="30%">
        <img src="docs/screenshots/mobile-browser-view-live.png" alt="Mobile Responsive Browser Live View" /><br/>
        <sub><b>Mobile Live View</b> — Responsive view-only stream on iPhone</sub>
      </td>
    </tr>
  </table>
</details>

---

## Architecture

All state transitions run through a single Tokio `mpsc` Engine Actor in `apps/host`. Desktop and iPhone clients sync `AppFacade` projections (`crates/client`) over monotonic `seq` cursors and render shared GPUI views (`crates/ui` + `DesignTokens`). Remote traffic passes through an untrusted `apps/relay` over `Noise_IK_25519_ChaChaPoly_BLAKE2s`; `bridge.rs` terminates Noise on the Mac and mints ephemeral **Device** credentials for the local WebSocket gateway.

```mermaid
flowchart LR
    subgraph Clients["Clients (Shared GPUI + AppFacade)"]
        Desktop["Mac Desktop (apps/desktop) — Owner Role"]
        Mobile["iPhone App (apps/mobile) — Device Role + UIKit & Keychain"]
    end

    Relay["apps/relay — Opaque Ciphertext Relay"]

    subgraph Host["apps/host (Mac Daemon — Trust Root)"]
        GW["server.rs — WS Gateway (Owner / Ephemeral Device + MediaUploadGrant)"]
        Bridge["bridge.rs — Noise IK + 3s Revocation Check"]
        Engine["engine.rs + office.rs + workflow.rs — Single Actor"]
        Store[("crates/store & memory — SQLite WAL")]
        Vault[("crates/vault & skills — vault.enc (XChaCha20) + lockfile")]
    end

    subgraph Untrusted["Untrusted Execution Boundary"]
        Runtimes["Claude Code / agy / Codex CLI — Stream I/O + Seatbelt"]
        MCP["pao-host mcp — ego-browser, git_run, pkg_install"]
        ExtMCP["External HTTP MCPs (~/.pao/mcp_servers.json, e.g. Clipflow)"]
    end

    Desktop <-->|"Direct WS + Owner Token"| GW
    Mobile <-->|"Noise IK"| Relay
    Relay <-->|"Noise IK"| Bridge
    Bridge <-->|"Local WS + Ephemeral Device Token"| GW
    GW <-->|"Command / Query / Events"| Engine
    Engine <--> Store
    Engine <--> Vault
    Engine <-->|"control_request / stream-json"| Runtimes
    Runtimes <-->|"MCP (stdio)"| MCP
    Runtimes -.->|"Scoped Bearer"| ExtMCP
    Mobile -.->|"64 KiB Stream (Ephemeral MediaImport Grant)"| ExtMCP
    MCP -.->|"Origin-checked secrets & locked skills"| Vault
```

**Workspace dependency direction:**

```text
apps/*  ──►  (agents, browser, vault, store, memory, skills, e2e, client, ui)  ──►  crates/core  ──►  crates/protocol
```

---

## Security & Policy Model

Every tool invocation passes through `crates/core::evaluate` top-to-bottom before execution ([`docs/SECURITY.md`](docs/SECURITY.md), [`docs/POLICY.md`](docs/POLICY.md)):

| Priority | Rule | Result |
|---|---|---|
| **1** | Input accesses `PAO_HOME` DBs, tokens, or vault outside the active `device-workspaces/<id>` | **Hard Deny** |
| **2** | Input touches `~/.ssh`, `Library/Keychains`, `security find-/dump`, `~/.aws`, `~/.gnupg`, CLI auth files, browser cookie/profile stores, `.git-credentials`, or `.netrc` | **Hard Deny** |
| **3** | Blocked capture shells (`pbpaste`, `screencapture`) or autostart/shell-rc writes (`~/.zshrc`, `LaunchAgents`, `~/.ssh/authorized_keys`) | **Hard Deny** |
| **4** | Active `skill_load` policy or role ceiling omits the requested tool *(skills only narrow permissions)* | **Deny** |
| **5** | `ALWAYS_ASK` (`mcp__pao__blog_publish`), indirect publish clicks, `sudo`, `rm -rf`, `pao-host`/`pao-relay` kill, destructive `git`, `brew`, or unsafe `pkg_install` | **Ask User (`Risk::High`, 1-Time `action_hash`)** |
| **6** | Remaining in-policy operations (bounded by macOS Seatbelt, workspace roots, and MCP path jails) | **Auto Allow** |

- **Owner vs. Ephemeral Device Roles (`ORCH-15`, `ORCH-19`):** Local Desktop uses `~/.pao/token` (**Owner**); remote devices receive per-connection in-memory tokens gated by `office_access` (`Off`/`ReadOnly`/`Manage`) and opt-in `local_cli_control`.
- **OS Sandboxing (`ADR-006`):** Claude Code shell commands and `pkg_install` run under macOS Seatbelt with workspace-only writes and `denyRead` over sensitive directories.
- **Native Encrypted Vault (`ADR-020`):** `vault.enc` uses `"PAOV1" || 24B nonce || XChaCha20-Poly1305(JSON)` with the key held solely in macOS Keychain (`dev.pao.vault`).
- **Workspace-Confined Uploads & Ephemeral Media Grants:** `mcp__pao__browser_upload_file` checks canonical paths inside the session workspace or `/tmp/clipflow-uploads` (max 20 files, 50 MiB). Mobile uploads fetch 15-minute `MediaImport`-only tokens via `Query::MediaUploadGrant` and stream in 64 KiB chunks.
- **E2E Relay (`ADR-018`):** `Noise_IK_25519_ChaChaPoly_BLAKE2s` with monotonic nonces prevents the relay from reading, forging, or replaying frames.

---

## Project Structure

```text
personal-agent-os/
├── Cargo.toml                 # Rust edition 2024 workspace manifest
├── deny.toml                  # cargo-deny license, advisory & source rules
├── project.config.json        # Project metadata & external DESIGN.md config
├── .agents/orchestration/     # Single-source registry.json synced with crates/core
├── crates/
│   ├── protocol/              # Wire types (ClientMsg, HostMsg, Command, Query, Event) + v1 fixtures
│   ├── core/                  # Pure domain logic: state machine, policy, action_hash, DAG, routing
│   ├── store/ & memory/       # SQLite WAL stores: events.db, publish_intents, AI Office, memory.db
│   ├── agents/                # Runtime adapters (Claude, agy, Codex, Direct API, Mock) + MCP injection
│   ├── client/                # AppFacade / AppSnapshot / AppIntent, sync engine, 64 KiB media uploader
│   ├── browser/               # Fixed ego-browser templates (UploadFiles, Login), SSRF/origin guards, Live JPEG
│   ├── vault/ & skills/       # Encrypted vault.enc + Keychain, SHA-256 locked skill.toml & SKILL.md
│   ├── e2e/                   # Noise IK handshake, 60 KiB chunking, replay protection
│   └── ui/                    # Shared GPUI UI (DesignTokens, Chat, Browser View, AI Office, UIKit bridges)
├── apps/
│   ├── host/                  # Single Engine Actor daemon, Axum WS gateway, MCP server, Noise bridge, CLI
│   ├── desktop/               # macOS GPUI client (+ offscreen snapshot feature)
│   ├── mobile/                # iOS GPUI client (Keychain invite & Noise identity)
│   └── relay/                 # Untrusted ciphertext WebSocket relay
├── ios/ & deploy/relay/       # Xcode deployment wrapper & Linux Relay systemd/Caddy/Docker bundle
├── skills/ & scripts/         # Built-in skills, CI gate (check.sh), KB gate (kb-gate.sh), iOS deploy scripts
└── docs/                      # Architecture, PRD, Policy, UI_SPEC, ADRs (ADR-001~032), decisions.tsv
```

---

## Quick Start

### Prerequisites & Build

- **macOS** (for `pao-host`, `pao-desktop`, Keychain, Seatbelt, and iOS builds; `pao-relay` builds on Linux/macOS)
- **Rust Edition 2024** (`rustup update stable`), **Agent CLI** (`claude` / `agy` / `codex`)
- **Optional:** `ego-browser` (`~/.local/bin/ego-browser`), paired `clipflow-server` in `~/.pao/mcp_servers.json`, Xcode + `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`

```sh
git clone https://github.com/jj2084jj/personal-agent-os.git
cd personal-agent-os
cargo build --release -p pao-host -p pao-desktop    # Add -p pao-relay for remote access
```

### Local Mode & Terminal REPL

```sh
# Terminal 1 — Start Host daemon (ws://127.0.0.1:7878/ws, data in ~/.pao/)
./target/release/pao-host serve

# Terminal 2 — Launch GPUI Desktop UI (or terminal REPL: pao-host repl)
./target/release/pao-desktop
```

### Remote E2E Relay & iPhone

```sh
# 1. Start Relay (or deploy via deploy/relay/) and point Host to it
./target/release/pao-relay 0.0.0.0:8787
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host serve

# 2. Generate a single-use 5-minute pairing invite (or use Desktop: Admin -> Devices)
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host pair

# 3a. Remote Mac Desktop                     # 3b. Physical iPhone (or scripts/ios-sim.sh)
PAO_INVITE='<invite-json>' ./target/release/pao-desktop
PAO_RELAY_URL=ws://<mac-lan-ip>:8787 ./scripts/ios-device.sh <IPHONE_UDID>
```

> On first iPhone launch without a baked invite, copy the invite JSON on Mac and tap **Paste to Connect** on iPhone. The invite (with one-time `code` stripped) and Noise keypair persist in iOS Keychain.

<details>
  <summary>CLI Reference (Accounts, Secrets, Skills, Devices, Stats)</summary>

```sh
# Encrypted accounts & secrets (~/.pao/vault.enc + macOS Keychain)
./target/release/pao-host account add github-work --service GitHub --origin https://github.com --username octocat
./target/release/pao-host account import passwords.csv
./target/release/pao-host account list | remove <id>
./target/release/pao-host secret set <id>

# Skill registry & isolated evaluation
./target/release/pao-host skill list | show <id> | install <dir> | pin <id> [ver] | enable <id> | disable <id>
./target/release/pao-host skill eval <id> [--candidate <dir>] [--model haiku]

# Paired devices & telemetry
./target/release/pao-host device list | revoke <device-id>
./target/release/pao-host stats
```

</details>

<details>
  <summary>Environment Variables</summary>

| Variable | Default | Description |
|---|---|---|
| `PAO_HOME` | `~/.pao` | Host data dir (`events.db`, `memory.db`, `token`, `vault.enc`, `mcp_servers.json`) |
| `PAO_ADDR` | `127.0.0.1:7878` | Host WebSocket listen address |
| `PAO_CLAUDE_BIN` / `PAO_AGY_BIN` / `PAO_CODEX_BIN` | `claude` / `agy` / `codex` | Override agent CLI binary paths |
| `PAO_EGO_BIN` | `~/.local/bin/ego-browser` | Override `ego-browser` executable path |
| `PAO_WORKSPACE` | `~/Desktop/work` | Default workspace path pre-filled in Desktop UI |
| `PAO_RELAY_URL` | *(unset)* | Relay WebSocket URL (`ws://` or `wss://`); enables `bridge.rs` |
| `PAO_INVITE` | *(unset)* | Pairing invite JSON for remote `pao-desktop` / `pao-mobile` |
| `PAO_TASK_BUDGET_USD` | *(unset)* | Per-task API cost cap in USD |
| `PAO_WINDOW_SIZE` | `1100x760` | Override Desktop window dimensions (e.g. `390x844`) |
| `PAO_ALLOW_LOOPBACK_BROWSER` | `1` | Set `0` to restrict `ego-browser` to public URLs |
| `PAO_MCP_BLOCK_ALWAYS_ASK` | `0` | Set `1` to block `ALWAYS_ASK` tools on hookless runtimes |
| `CLIPFLOW_UPLOAD_URL` / `CLIPFLOW_API_TOKEN` | *(granted at runtime)* | Optional Clipflow upload overrides (never baked into binaries) |

</details>

---

## Testing & Documentation

```sh
./scripts/check.sh                                        # rustfmt, clippy (-D warnings), workspace tests, deny, audit
./scripts/kb-gate.sh                                      # Docs, policy, intent, and KB link integrity gate
cargo check --target aarch64-apple-ios -p pao-mobile      # Verify iOS aarch64 cross-compilation

# Offscreen GPUI snapshot rendering (matches screenshots above)
cargo build --release -p pao-desktop --features snapshot
PAO_SNAPSHOT=preview.png PAO_SNAPSHOT_THEME=light PAO_SNAPSHOT_VIEW=chat ./target/release/pao-desktop
```

- [`docs/README.md`](docs/README.md) — Canonical document & product-spec index
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) & [`docs/PROTOCOL.md`](docs/PROTOCOL.md) — Engine Actor internals & WebSocket v1 wire contract
- [`docs/SECURITY.md`](docs/SECURITY.md) & [`docs/DECISIONS.md`](docs/DECISIONS.md) — Threat model, Seatbelt boundaries & ADRs (`ADR-001`–`ADR-032`)
- [`docs/PRD.md`](docs/PRD.md), [`docs/POLICY.md`](docs/POLICY.md), [`docs/UI_SPEC.md`](docs/UI_SPEC.md), & [`docs/policy/README.md`](docs/policy/README.md) — Product specs & policies
- [`docs/ORCHESTRATION.md`](docs/ORCHESTRATION.md), [`docs/MODEL_SWITCHING_ARCHITECTURE.md`](docs/MODEL_SWITCHING_ARCHITECTURE.md), & [`docs/ROADMAP.md`](docs/ROADMAP.md) — Multi-agent orchestration, provider switching & roadmap
