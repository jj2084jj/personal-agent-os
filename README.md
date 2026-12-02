<p align="center">
  <img src="docs/screenshots/logo.svg" alt="Personal Agent OS" width="96" />
</p>

<h1 align="center">Personal Agent OS (PAO)</h1>

<p align="center">
  <strong>Control Claude Code on your Mac from Desktop &amp; iPhone — with event-sourced state, mandatory approvals, OS sandboxing, and Noise IK E2E encryption.</strong>
</p>

<p align="center">
  <a href="#screenshots">screenshots</a> ·
  <a href="#system-architecture">architecture</a> ·
  <a href="#core-execution-flows">flows</a> ·
  <a href="#project-structure">structure</a> ·
  <a href="#prerequisites--installation">install</a> ·
  <a href="#running-the-system">quick start</a> ·
  <a href="#security-model">security</a> ·
  <a href="#design-documentation">docs</a>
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
  <img src="docs/screenshots/desktop-chat-approval.png" alt="Personal Agent OS Desktop UI with Live High-Risk Approval Card" width="74%" />
  <img src="docs/screenshots/mobile-chat.png" alt="Personal Agent OS Mobile Responsive UI" width="24%" />
</p>

**the security-first Rust runtime your Claude Code lives on.**

- **every tool call goes through you** — Claude Code runs with `--setting-sources "" --strict-mcp-config --permission-prompt-tool stdio` and explicit `permissions.ask` rules. every write, shell command, or login must pass the Host Policy Engine and a canonical SHA-256 `action_hash` approval. [approval flow →](#1-message-streaming--tool-approval)
- **detach and switch networks freely** — the Mac Host owns all state in an append-only SQLite WAL event log (`~/.pao/events.db`). close the desktop app or move from Wi-Fi to cellular on iPhone; reconnecting replays missed events by `seq` and deduplicates offline commands by `cmd_id`. [state machine →](#3-task-lifecycle-state-machine)
- **control from iPhone, zero plaintext on the relay** — remote devices pair via 5-minute one-time invites and communicate through `apps/relay` using `Noise_IK_25519_ChaChaPoly_BLAKE2s`. the relay only sees opaque frames, and stolen phones are blocked from owner-only actions. [remote pairing →](#2-end-to-end-encrypted-remote-pairing--relay)
- **sandboxed even after approval** — approved Bash commands still execute inside macOS Seatbelt with workspace-confined writes and `denyRead` over `~/.ssh`, Keychain, `~/.aws`, `~/.gnupg`, `~/.claude`, and `~/.pao`. [security model →](#security-model)
- **zero-exposure browser logins & native vault** — AI never writes JavaScript and never sees secrets. fixed `ego-browser` templates verify `location.origin` before injecting passwords decrypted from `vault.enc` (`XChaCha20-Poly1305`, key in macOS Keychain), with `handOff`/`resume` for 2FA and CAPTCHAs. [browser & vault →](#5-zero-exposure-browser-login--dag-workflows)
- **multi-agent DAG workflows & locked skills** — run parallel steps in isolated `git worktree` branches with budget caps and timeouts, and constrain agent tool surfaces with SHA-256-locked `skill.toml` policies. [project structure →](#project-structure)
- **native Rust + GPUI, no Electron** — one shared GPUI interface powers both macOS Desktop and iOS, backed by a UI-independent Tokio sync engine (`crates/client`). [quick start →](#running-the-system)

---

## Table of Contents

- [Core Design Principles](#core-design-principles)
- [Screenshots](#screenshots)
- [System Architecture](#system-architecture)
- [Core Execution Flows](#core-execution-flows)
  - [1. Message Streaming & Tool Approval](#1-message-streaming--tool-approval)
  - [2. End-to-End Encrypted Remote Pairing & Relay](#2-end-to-end-encrypted-remote-pairing--relay)
  - [3. Task Lifecycle State Machine](#3-task-lifecycle-state-machine)
  - [4. Policy Evaluation Pipeline](#4-policy-evaluation-pipeline)
  - [5. Zero-Exposure Browser Login & DAG Workflows](#5-zero-exposure-browser-login--dag-workflows)
- [Project Structure](#project-structure)
- [Prerequisites & Installation](#prerequisites--installation)
- [Running the System](#running-the-system)
  - [Local Mode (Mac Host + Desktop UI)](#local-mode-mac-host--desktop-ui)
  - [Remote Access via E2E Relay](#remote-access-via-e2e-relay)
  - [iPhone / iOS App](#iphone--ios-app)
  - [CLI Reference (Accounts, Skills, Stats, Pairing)](#cli-reference-accounts-skills-stats-pairing)
- [Environment Variables](#environment-variables)
- [Security Model](#security-model)
- [Testing & Verification](#testing--verification)
- [Design Documentation](#design-documentation)

---

## Core Design Principles

1. **The Host is the single source of truth.** All task states, approvals, sessions, and workflows live in the Mac Host daemon's append-only SQLite event log (`~/.pao/events.db`). Desktop and iOS clients are reactive views synced via monotonic `seq` cursors.
2. **AI output is untrusted input.** Tool calls, multi-step workflow DAGs, browser actions, and web page contents are treated as untrusted proposals and validated by the Host Policy Engine.
3. **Task lifecycle is decoupled from client connectivity.** If your Mac client closes or your iPhone switches between Wi-Fi and cellular, tasks keep running or pause at `WaitingForApproval`. Reconnecting replays missed events without gaps or duplicates.
4. **Fail closed when uncertain.** Approval timeouts (default 10 min), Host crashes, or agent process exits never auto-retry external side effects; in-flight work transitions to `Expired` or `Interrupted` until explicitly resumed by the user.

---

## Screenshots

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-chat-approval.png" alt="Chat & Live Tool Approval" /><br/>
      <sub><b>Desktop Chat &amp; Live Approval Gate</b> — Markdown rendering, tool logs, Approval Inbox badge, and High-risk <code>Bash</code> approval controls</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-artifacts.png" alt="Workspace Artifact Viewer" /><br/>
      <sub><b>Workspace-Confined Artifact Viewer</b> — Inspect files and browser screenshots generated inside the session workspace (symlink-checked)</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-admin-workflows.png" alt="DAG Workflow Monitor" /><br/>
      <sub><b>Admin: Multi-Agent DAG Workflows</b> — Real-time step status across isolated <code>git worktree</code> parallel tasks</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-admin-stats.png" alt="Host Telemetry & Cost Stats" /><br/>
      <sub><b>Admin: Telemetry &amp; Audit Stats</b> — Task success rate, tool executions, human approvals, policy denials, and API cost</sub>
    </td>
  </tr>
</table>

---

## System Architecture

All state mutations are serialized through a single Tokio `mpsc` Engine Actor inside `apps/host`. Remote clients connect through an untrusted `apps/relay` server using `Noise_IK_25519_ChaChaPoly_BLAKE2s` end-to-end encryption; `bridge.rs` terminates Noise on the Host and forwards plaintext to the local WebSocket gateway under a restricted **Device** role.

```mermaid
flowchart LR
    subgraph Clients["Clients (Shared GPUI + UI-Independent Sync)"]
        Desktop["Mac Desktop (apps/desktop) — Owner Role"]
        Mobile["iPhone App (apps/mobile) — Device Role + Keychain"]
    end

    Relay["apps/relay — Opaque Ciphertext Relay (/host/room, /client/room)"]

    subgraph Host["apps/host (Mac Daemon — Trust Root)"]
        GW["server.rs — Axum WS Gateway (Owner / Device Tokens)"]
        Bridge["bridge.rs — Noise IK Decryption + 3s Revocation Check"]
        Engine["engine.rs + workflow.rs — Single Actor (Policy, Approval, DAG)"]
        Store[("crates/store — SQLite WAL (events + commands)")]
        Vault[("crates/vault & skills — vault.enc (XChaCha20), Keychain, lockfile")]
    end

    subgraph Untrusted["Untrusted Execution Boundary"]
        Claude["Claude Code CLI — stream-json (stdio) + macOS Seatbelt"]
        MCP["pao-host mcp — Fixed JS Templates, ego-browser, Credential Broker"]
    end

    Desktop <-->|"Direct WS + Owner Token"| GW
    Mobile <-->|"Noise IK Ciphertext"| Relay
    Relay <-->|"Noise IK Ciphertext"| Bridge
    Bridge <-->|"Local WS + Device Token"| GW
    GW <-->|"Command / Subscribe / Query"| Engine
    Engine <--> Store
    Engine <--> Vault
    Engine <-->|"stdio JSON (can_use_tool)"| Claude
    Claude <-->|"MCP JSON-RPC (stdio)"| MCP
    MCP -.->|"Origin-checked secrets & skills"| Vault
```

**Dependency direction (enforced across the workspace):**

```text
apps/*  ──►  (agents, browser, vault, store, skills, e2e, client, ui)  ──►  crates/core  ──►  crates/protocol
```

---

## Core Execution Flows

### 1. Message Streaming & Tool Approval

Claude Code runs with `--setting-sources "" --strict-mcp-config --permission-prompt-tool stdio` and explicit `permissions.ask` rules so **every** tool invocation passes through the Host Engine.

```mermaid
sequenceDiagram
    actor User
    participant Client as Desktop / iPhone (crates/client)
    participant Host as Host Engine (apps/host)
    participant DB as SQLite Event Store
    participant Claude as Claude Code CLI (Seatbelt)

    User->>Client: Send message
    Client->>Host: Command::SendMessage (cmd_id)
    Host->>DB: Check commands table (idempotency) & append TaskCreated
    Host->>Claude: stdin user JSON (spawns / --resume if needed)
    Claude-->>Host: stream_event (text_delta)
    Host-->>Client: HostMsg::Delta (live stream, not persisted)

    Claude->>Host: control_request (can_use_tool: Bash)
    Host->>Host: pao_core::evaluate() -> Decision::Ask(Risk::High)
    Host->>Host: action_hash = SHA256(canonical JSON)
    Host->>DB: Append ApprovalRequested + WaitingForApproval
    Host-->>Client: Broadcast ApprovalRequested

    User->>Client: Click Approve / Approve for Session / Reject
    Client->>Host: Command::RespondApproval (approval_id, action_hash)
    Host->>Host: verify_approval() (hash match, TTL, single-use)
    Host->>DB: Append ApprovalResolved + Running
    Host->>Claude: control_response (allow / deny)
    Claude-->>Host: tool_result + usage + TurnEnded
    Host->>DB: Append ToolFinished + Usage + Completed
    Host-->>Client: Broadcast Events
```

### 2. End-to-End Encrypted Remote Pairing & Relay

```mermaid
sequenceDiagram
    participant Mac as Mac Desktop (Owner)
    participant Host as Host Daemon + bridge.rs
    participant Relay as apps/relay (Untrusted)
    participant Phone as iPhone App (Device)

    Host->>Relay: Connect /host/{room} (room = host_pubkey[..16])
    Mac->>Host: Query::CreateInvite (Owner token required)
    Host-->>Mac: Invite JSON { relay, room, host_public, 5-min one-time code }
    Mac-->>Phone: Copy / QR Invite (Universal Clipboard)

    Phone->>Phone: Generate & save Noise keypair in iOS Keychain
    Phone->>Relay: Connect /client/{room}
    Phone->>Relay: Noise IK Msg 1 (encrypted DeviceHello + pair_code)
    Relay->>Host: Forward opaque binary frame [DATA | conn_id]
    Host->>Host: host_accept() -> verify one-time code & register device key
    Host->>Relay: Noise IK Msg 2 ("ok")
    Relay->>Phone: Forward opaque reply -> Channel established

    Phone->>Host: Encrypted ClientMsg::Hello (resume_from: last_seq)
    Host->>Host: bridge.rs injects in-memory Device token -> local WS Gateway
    Host-->>Phone: Encrypted Welcome + Event backlog + Live stream
```

### 3. Task Lifecycle State Machine

Invalid state transitions are rejected by `crates/core::can_transition` before any event is written.

```mermaid
stateDiagram-v2
    [*] --> Queued
    Queued --> Planning
    Queued --> Running
    Planning --> Running

    Running --> WaitingForApproval: Tool requires approval
    WaitingForApproval --> Running: Approved / Denied / Expired
    Running --> WaitingForInput
    WaitingForInput --> Running
    Running --> Paused
    Paused --> Running
    Running --> Retrying
    Retrying --> Running

    Running --> Completed
    Running --> Failed
    Running --> Cancelled
    WaitingForApproval --> Cancelled

    Running --> Interrupted: Host restart / Agent exit
    WaitingForApproval --> Interrupted: Host restart (Approval Abandoned)
    Interrupted --> Recovering
    Recovering --> Running
    Interrupted --> Cancelled: User starts next turn (--resume)

    Completed --> [*]
    Failed --> [*]
    Cancelled --> [*]
```

### 4. Policy Evaluation Pipeline

Every tool call goes through `crates/core::evaluate` in strict top-to-bottom priority order:

| Priority | Rule | Result |
|---|---|---|
| **1** | Input references `PAO_HOME` (`~/.pao` DB, token, vault) | **Hard Deny** |
| **2** | Input matches sensitive fragments (`~/.ssh`, `Library/Keychains`, `security find-/dump`, `~/.aws/credentials`, `~/.gnupg`, `~/.claude/.credentials`) | **Hard Deny** |
| **3** | An active skill is loaded via `skill_load` and tool is outside its `allowed_tools` | **Deny** *(skills only narrow permissions)* |
| **4** | Read-only Host MCP tools (`browser_snapshot`, `browser_accounts`, `skill_list`, `skill_load`) | **Auto Allow** |
| **5** | `Read`, `Glob`, `Grep`, `LS` strictly inside the session workspace (no `..`) | **Auto Allow** |
| **6** | Tool previously approved for session (except `ALWAYS_ASK`: `browser_login`) | **Allow** |
| **7** | Everything else (`Bash`/`WebFetch`/`browser_login` = High, writes/browser = Medium, reads outside workspace = Low) | **Ask User** |

### 5. Zero-Exposure Browser Login & DAG Workflows

- **Browser Automation (`crates/browser` + `crates/vault`):** The AI never writes JavaScript. It calls typed MCP tools (`browser_goto`, `browser_snapshot`, `browser_click`, `browser_fill`, `browser_login`, `browser_handoff`, `browser_resume`). Page snapshots are wrapped in `<untrusted_page_content>` to mitigate indirect prompt injection. For `browser_login`, the Host verifies `location.origin` against `allowed_origins` inside a fixed template, injects the secret decrypted from `vault.enc`, and scrubs the secret from all stdout/stderr. When the session closes, MCP `stdin` EOF automatically closes the session's `ego-browser` task space.
- **Multi-Agent DAG Workflows (`apps/host/src/engine/workflow.rs`):** Users or AI proposals (`mcp__pao__workflow_run`) define up to 20 steps with `depends_on`, concurrency `1..=4`, `budget_usd`, and per-step `timeout_secs`. `crates/core::validate_workflow` checks for cycles via Kahn's algorithm. Steps with `isolate: true` run in parallel inside separate `git worktree` branches (`pao/<workflow>/<step>`), while shared-workspace steps are serialized via resource locking.

---

## Project Structure

```text
personal-agent-os/
├── Cargo.toml                 # Workspace manifest (Rust edition 2024)
├── crates/
│   ├── protocol/              # Wire types (ClientMsg, HostMsg, Command, Query, Event) + v1 fixtures
│   ├── core/                  # Pure domain logic (no IO): state machine, policy, SHA-256 hash, DAG validation
│   ├── store/                 # Append-only SQLite WAL event log + command idempotency table
│   ├── agents/                # Claude Code CLI adapter (stream-json + Seatbelt sandbox) & deterministic Mock
│   ├── client/                # UI-independent sync client: reconnect backoff, resume_from, inflight queue, State::apply
│   ├── browser/               # ego-browser fixed JS templates, URL allowlist, Origin check, handOff/resume
│   ├── vault/                 # Account registry (accounts.json) + XChaCha20-Poly1305 vault.enc (Keychain key)
│   ├── skills/                # Skill registry (skill.toml policy + SKILL.md), SHA-256 lockfile, progressive disclosure
│   ├── e2e/                   # Noise_IK_25519_ChaChaPoly_BLAKE2s encryption, 60KB chunking, replay defense
│   └── ui/                    # Shared GPUI UI for macOS Desktop & iOS (Chat, Artifacts, Admin 6 tabs, IME input)
├── apps/
│   ├── host/                  # Host daemon: Single Engine Actor, Axum WS gateway, MCP server, Relay bridge, CLI
│   ├── desktop/               # macOS GPUI client (Direct WS or PAO_INVITE Relay) + offscreen snapshot feature
│   ├── mobile/                # iOS GPUI client (Keychain invite & device key storage)
│   └── relay/                 # Zero-knowledge ciphertext WebSocket relay server
├── ios/                       # Xcode project wrapper for signing and deploying apps/mobile to iPhone
├── deploy/relay/              # Production Relay deployment bundle (systemd unit, Caddyfile, Dockerfile, install.sh)
├── skills/                    # Built-in skill definitions compiled into crates/skills
├── scripts/                   # CI gate (check.sh) & iOS build/deploy scripts (ios-sim.sh, ios-device.sh)
└── docs/                      # Architecture, Protocol, Security, Decisions (ADRs), Feasibility, Roadmap, Screenshots
```

---

## Prerequisites & Installation

### Requirements

- **OS:** macOS (required for `pao-host`, `pao-desktop`, macOS Keychain, Seatbelt sandbox, and iOS builds; `pao-relay` can run on Linux or macOS)
- **Rust:** Stable toolchain supporting **Rust Edition 2024** (`rustup update stable`)
- **Claude Code CLI:** Installed and authenticated (`claude` in `$PATH`, or point `PAO_CLAUDE_BIN` to it)
- **Optional — Browser automation:** `ego-browser` installed at `~/.local/bin/ego-browser` (or configure `PAO_EGO_BIN`)
- **Optional — iOS builds:** Xcode + Apple Developer team + Rust iOS targets:
  ```sh
  rustup target add aarch64-apple-ios aarch64-apple-ios-sim
  ```
- **Optional — Security CI checks:** `cargo install cargo-deny cargo-audit`

### Clone & Build

```sh
git clone https://github.com/jj2084jj/personal-agent-os.git
cd personal-agent-os

# Build Host daemon and macOS GPUI Desktop client
cargo build --release -p pao-host -p pao-desktop

# (Optional) Build the E2E Relay server
cargo build --release -p pao-relay
```

> **Note on GPUI:** `apps/desktop` and `crates/ui` pin `gpui` and `gpui_platform` from `zed-industries/zed` (with `features = ["runtime_shaders", "font-kit"]`). The first build fetches and compiles GPUI from Git.

---

## Running the System

### Local Mode (Mac Host + Desktop UI)

**Terminal 1 — Start the Host daemon:**

```sh
./target/release/pao-host serve
# Listens on ws://127.0.0.1:7878/ws
# Stores events.db and 0600 auth token in ~/.pao/
```

**Terminal 2 — Launch the GPUI Desktop client:**

```sh
./target/release/pao-desktop
```

Or use the lightweight terminal REPL (useful for development or headless workflows):

```sh
./target/release/pao-host repl
# Inside REPL:
#   /new [claude|mock] [workspace] [model]
#   /approve | /approve-session | /reject
#   /cancel | /stop
```

---

### Remote Access via E2E Relay

To connect from another Mac or an iPhone over any network without exposing plaintext to the relay server:

**1. Start the Relay server** (locally on LAN or on a cloud server behind TLS reverse proxy — see `deploy/relay/`):

```sh
./target/release/pao-relay 0.0.0.0:8787
```

**2. Start the Host daemon connected to the Relay:**

```sh
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host serve
```

**3. Generate a one-time pairing invite (valid for 5 minutes, single-use):**

- From the **Mac Desktop app**: open **Admin → Devices → Add Device** and copy the invite JSON (or display the QR).
- Or from the **CLI**:
  ```sh
  PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host pair
  ```

**4. Connect a remote Desktop client using the invite:**

```sh
PAO_INVITE='<invite-json>' ./target/release/pao-desktop
```

---

### iPhone / iOS App

#### Option A: iOS Simulator

```sh
# Boot an iOS Simulator first, then run:
PAO_INVITE='<invite-json>' ./scripts/ios-sim.sh
```

#### Option B: Physical iPhone (via Xcode)

1. Ensure `pao-relay` is reachable from your iPhone and `pao-host serve` is running with the same `PAO_RELAY_URL`.
2. Sign and deploy with your device UDID:
   ```sh
   PAO_RELAY_URL=ws://<mac-lan-ip>:8787 ./scripts/ios-device.sh <IPHONE_UDID>
   ```
3. On first launch without a baked invite, copy the invite JSON on your Mac (**Admin → Devices → Add Device**) and tap **Paste to Connect** on the iPhone (Universal Clipboard). The invite and device Noise key are stored in the iPhone Keychain for automatic reconnection on subsequent launches.

---

### CLI Reference (Accounts, Skills, Stats, Pairing)

```sh
# Account & Encrypted Vault management (secrets stored in ~/.pao/vault.enc, key in Keychain)
./target/release/pao-host account add github-work \
  --service GitHub --alias engineering --purpose "PR reviews" \
  --origin https://github.com --username octocat
./target/release/pao-host account import passwords.csv   # CSV or `url user pass` lines
./target/release/pao-host account list
./target/release/pao-host account remove github-work

# Skill registry & isolated evaluation
./target/release/pao-host skill list
./target/release/pao-host skill show <id>
./target/release/pao-host skill install /path/to/skill-dir
./target/release/pao-host skill pin <id> [version]
./target/release/pao-host skill enable <id> | disable <id>
./target/release/pao-host skill eval <id> [--candidate /path/to/new-skill] [--model haiku]

# Paired devices & telemetry
./target/release/pao-host device list
./target/release/pao-host device revoke <device-id>      # Disconnects active session within 3s
./target/release/pao-host stats                          # Success rate, approvals, denials, cost
```

---

## Environment Variables

| Variable | Default | Description |
|---|---|---|
| `PAO_HOME` | `~/.pao` | Host data directory (`events.db`, `token`, `vault.enc`, `accounts.json`, `devices.json`, `skills.lock.json`) |
| `PAO_ADDR` | `127.0.0.1:7878` | Host WebSocket listen address (set to Tailscale IP for private-network direct access) |
| `PAO_CLAUDE_BIN` | `claude` | Path to the Claude Code CLI executable |
| `PAO_EGO_BIN` | `~/.local/bin/ego-browser` | Path to the `ego-browser` executable for MCP browser tools |
| `PAO_WORKSPACE` | `~/Desktop/work` | Default workspace path pre-filled in the Desktop UI |
| `PAO_RELAY_URL` | *(unset)* | Relay WebSocket URL (`ws://` or `wss://`); enables `bridge.rs` for remote devices |
| `PAO_TASK_BUDGET_USD` | *(unset)* | Per-task API cost cap in USD; stops runaway loops automatically |
| `PAO_INVITE` | *(unset)* | Pairing invite JSON to connect `pao-desktop` or `pao-mobile` via Relay |
| `PAO_WINDOW_SIZE` | `1100x760` | Override desktop window size (`WxH`, e.g., `390x844` to preview phone layout on Mac) |

---

## Security Model

Personal Agent OS enforces defense-in-depth across five explicit trust boundaries (`docs/SECURITY.md`):

- **Owner vs. Device Role Separation (ADR-019):** Local clients authenticate with `~/.pao/token` (**Owner**), while remote clients via `bridge.rs` receive an in-memory **Device** token. Only the Mac Owner can generate pairing invites, revoke devices, save/delete vault accounts, or install/toggle skills — preventing a stolen phone from escalating privileges.
- **Tamper-Proof Approvals:** Every `ApprovalRequest` includes a canonical SHA-256 `action_hash` over `(approval_id, task_id, tool, input)`. `RespondApproval` must echo the exact hash before expiry and each `approval_id` is consumed at most once.
- **OS Sandboxing (ADR-006):** Even after human approval, Claude Code Bash commands execute inside macOS Seatbelt with workspace-only writes and `denyRead` covering `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/Library/Keychains`, `~/.claude`, `~/.codex`, and `PAO_HOME`.
- **Native Encrypted Vault (ADR-020):** `vault.enc` uses `"PAOV1" || 24-byte random nonce || XChaCha20-Poly1305(JSON)` with fixed AAD and atomic `0600` replacement. The 256-bit key lives solely in macOS Keychain (`dev.pao.vault`).
- **End-to-End Encrypted Relay (ADR-018):** `Noise_IK_25519_ChaChaPoly_BLAKE2s` with monotonic nonces ensures the Relay cannot read, forge, replay, or reorder messages.

---

## Testing & Verification

```sh
# Full CI gate: rustfmt, clippy (-D warnings), workspace tests, cargo-deny, cargo-audit
./scripts/check.sh

# Live integration tests (ignored by default; uses real Claude / ego-browser / Keychain)
cargo test -p pao-host --test claude_live -- --ignored --test-threads=1
cargo test -p pao-host --test mcp -- --ignored --test-threads=1
cargo test -p pao-browser -p pao-vault -- --ignored

# Offscreen GPUI UI snapshot rendering (no macOS screen recording permission needed)
cargo build --release -p pao-desktop --features snapshot
PAO_SNAPSHOT=preview.png PAO_SNAPSHOT_VIEW=chat ./target/release/pao-desktop
```

---

## Design Documentation

Detailed architecture notes, wire contracts, threat matrices, and Architecture Decision Records (ADR-001 through ADR-023) live in `docs/`:

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) — Single Engine Actor, domain state machine, agent mapping, and trust boundaries
- [`docs/PROTOCOL.md`](docs/PROTOCOL.md) — WebSocket wire protocol, version negotiation, replay cursors, and idempotency
- [`docs/SECURITY.md`](docs/SECURITY.md) — Threat model (T1–T22), Seatbelt sandbox, Credential Broker, and explicit non-guarantees
- [`docs/DECISIONS.md`](docs/DECISIONS.md) — Architecture Decision Records (ADR-001 to ADR-023)
- [`docs/FEASIBILITY.md`](docs/FEASIBILITY.md) — Live protocol measurements and spike findings
- [`docs/ROADMAP.md`](docs/ROADMAP.md) — Phase-by-phase implementation status and acceptance criteria
