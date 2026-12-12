use pao_host::engine::{Config, Engine};
use std::path::PathBuf;

const USAGE: &str = "usage:
  pao-host serve                         run the host daemon
  pao-host repl                          terminal client
  pao-host account list
  pao-host account add <id> --service S --alias A --purpose P --origin https://host [--origin …] --username U
                                         (password is read from the terminal, stored in the macOS Keychain)
  pao-host account import <file>         CSV export (name,url,username,password) or lines `url user pass`
  pao-host account remove <id>
  pao-host skill list | show <id> | install <dir> | pin <id> [<version>] | enable <id> | disable <id>
  pao-host skill eval <id> [--candidate <dir>] [--model haiku]
                                         run the skill's evals (real Claude, temp sandbox) and compare
  pao-host stats                         success rate, approvals, denials, cost, per-skill results
  pao-host pair                          show a one-time pairing QR (needs PAO_RELAY_URL)
  pao-host device list | revoke <id>     paired devices
  pao-host mcp --session <id>            MCP server (started by Claude Code, not by hand)
env: PAO_HOME (~/.pao), PAO_ADDR (127.0.0.1:7878), PAO_CLAUDE_BIN (claude), PAO_EGO_BIN (~/.local/bin/ego-browser),
     PAO_RELAY_URL (e.g. wss://relay.example.com; enables remote devices),
     PAO_TASK_BUDGET_USD (stop a task whose agent cost exceeds this)";

fn ego_bin() -> PathBuf {
    if let Some(env_bin) = std::env::var_os("PAO_EGO_BIN") {
        return PathBuf::from(env_bin);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let bridge = dir.join("browser-bridge.mjs");
        if bridge.is_file() {
            return bridge;
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .unwrap_or_default();
    PathBuf::from(home).join(".local/bin/ego-browser")
}

/// `--key value` lookup (repeatable keys return all values).
fn flags<'a>(args: &'a [String], key: &str) -> Vec<&'a str> {
    args.windows(2).filter(|w| w[0] == key).map(|w| w[1].as_str()).collect()
}

fn flag<'a>(args: &'a [String], key: &str) -> anyhow::Result<&'a str> {
    flags(args, key).first().copied().ok_or_else(|| anyhow::anyhow!("missing {key}\n\n{USAGE}"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = pao_host::data_dir()?;
    let addr = std::env::var("PAO_ADDR").unwrap_or_else(|_| "127.0.0.1:7878".into());
    match args.first().map(String::as_str).unwrap_or("serve") {
        "serve" => {
            tracing_subscriber::fmt().init();
            let token = pao_host::load_or_create_token(&dir)?;
            let cfg = Config {
                claude_bin: std::env::var_os("PAO_CLAUDE_BIN").map(PathBuf::from).unwrap_or_else(|| "claude".into()),
                agy_bin: std::env::var_os("PAO_AGY_BIN").map(PathBuf::from).unwrap_or_else(|| "agy".into()),
                codex_bin: std::env::var_os("PAO_CODEX_BIN").map(PathBuf::from).unwrap_or_else(|| "codex".into()),
                mcp: Some((std::env::current_exe()?, ego_bin())),
                task_budget_usd: std::env::var("PAO_TASK_BUDGET_USD").ok().and_then(|v| v.parse().ok()),
                ..Config::new(dir.clone())
            };
            let store = pao_store::Store::open(&dir.join("events.db"))?;
            let engine = Engine::spawn(cfg, store)?;
            let listener = tokio::net::TcpListener::bind(&addr).await?;
            let local = listener.local_addr()?;
            if !local.ip().is_loopback() {
                tracing::warn!("listening on non-loopback {local}; only expose this on a private network (Tailscale)");
            }
            tracing::info!("pao-host listening on ws://{local}/ws (data: {})", dir.display());
            let relay_url = std::env::var("PAO_RELAY_URL").ok();
            // Remote devices authenticate with per-connection ephemeral tokens bound to
            // their paired device identity (device role), never the owner's token.
            let device_sessions: pao_host::server::DeviceSessions = Default::default();
            if let Some(relay_url) = relay_url.clone() {
                let host = pao_host::devices::host_keypair().map_err(anyhow::Error::msg)?;
                tokio::spawn(pao_host::bridge::run_with_sessions(
                    pao_host::bridge::BridgeConfig {
                        relay_url,
                        host,
                        data_dir: dir.clone(),
                        local_ws: format!("ws://{local}/ws"),
                        token: String::new(),
                    },
                    Some(device_sessions.clone()),
                ));
            }
            let gateway = pao_host::server::Gateway {
                engine,
                owner_token: token,
                device_token: None,
                data_dir: dir.clone(),
                ego_bin: Some(ego_bin()),
                relay_url,
            };
            pao_host::server::serve_with_sessions(listener, gateway, device_sessions).await?;
        }
        "repl" => pao_host::client::run(&format!("ws://{addr}/ws"), pao_host::load_or_create_token(&dir)?).await?,
        "mcp" => {
            let session = flag(&args, "--session")?.to_string();
            let author_id = pao_host::mcp::resolve_author_id(&dir, &session);
            pao_host::mcp::run(pao_host::mcp::McpConfig {
                data_dir: dir,
                workspace: std::env::current_dir()?,
                ego_bin: ego_bin(),
                session_name: pao_browser::live::space_name(&session),
                session_id: session,
                author_id,
                block_always_ask: pao_host::mcp::block_always_ask_from_env(),
            })
            .await?;
        }
        "account" => account(&args[1..], &dir)?,
        "secret" => match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("set"), Some(id)) => {
                use std::io::IsTerminal;
                let secret = if std::io::stdin().is_terminal() {
                    rpassword::prompt_password(format!("secret for {id}: "))?
                } else {
                    let mut line = String::new();
                    std::io::stdin().read_line(&mut line)?;
                    line.trim_end_matches(['\r', '\n']).to_string()
                };
                if secret.trim().is_empty() {
                    anyhow::bail!("secret cannot be empty");
                }
                pao_vault::set_secret(&dir, id, &secret).map_err(anyhow::Error::msg)?;
                println!("saved secret `{id}` in the encrypted vault");
            }
            _ => println!("{USAGE}"),
        },
        "pair" => {
            let relay = std::env::var("PAO_RELAY_URL").map_err(|_| anyhow::anyhow!("set PAO_RELAY_URL"))?;
            let host = pao_host::devices::host_keypair().map_err(anyhow::Error::msg)?;
            let invite = pao_e2e::Invite {
                room: pao_e2e::room_of(&host.public),
                relay,
                host_public: hex::encode(&host.public),
                code: pao_host::devices::new_pairing_code(&dir).map_err(anyhow::Error::msg)?,
            };
            let json = serde_json::to_string(&invite)?;
            let qr = qrcode::QrCode::new(json.as_bytes()).map_err(|e| anyhow::anyhow!("qr: {e:?}"))?;
            println!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().quiet_zone(true).build());
            println!("{json}\n\nScan within 5 minutes. The code works once.");
        }
        "device" => match (args.get(1).map(String::as_str), args.get(2)) {
            (Some("list"), _) => {
                for d in pao_host::devices::list(&dir).map_err(anyhow::Error::msg)? {
                    println!("{}\t{}\tpaired {}", d.id, d.name, d.paired_at);
                }
            }
            (Some("revoke"), Some(id)) => {
                let removed = pao_host::devices::revoke(&dir, id).map_err(anyhow::Error::msg)?;
                println!(
                    "{}",
                    if removed { "revoked (live connections close within seconds)" } else { "no such device" }
                );
            }
            _ => println!("{USAGE}"),
        },
        "skill" if args.get(1).map(String::as_str) == Some("eval") => {
            let id = args.get(2).ok_or_else(|| anyhow::anyhow!("missing <id>\n\n{USAGE}"))?;
            let env = pao_host::eval::EvalEnv {
                claude_bin: std::env::var_os("PAO_CLAUDE_BIN").map(PathBuf::from).unwrap_or_else(|| "claude".into()),
                mcp_bin: std::env::current_exe()?,
                ego_bin: ego_bin(),
                model: flags(&args, "--model").first().copied().unwrap_or("haiku").to_string(),
            };
            let show = |label: &str, r: &pao_host::eval::Report| {
                println!("{label:<10} v{:<8} {}/{} passed  ${:.4}", r.version, r.passed, r.total, r.cost_usd);
                for n in &r.notes {
                    println!("           {n}");
                }
            };
            show("current", &pao_host::eval::run(&env, &dir, None, id).await?);
            if let Some(c) = flags(&args, "--candidate").first() {
                show("candidate", &pao_host::eval::run(&env, &dir, Some(std::path::Path::new(c)), id).await?);
                println!("install the candidate with: pao-host skill install {c}");
            }
        }
        "skill" => skill(&args[1..], &dir)?,
        "stats" => {
            let store = pao_store::Store::open(&dir.join("events.db"))?;
            if args.iter().any(|a| a == "--employees") {
                let snap = store.office_snapshot(&std::collections::HashMap::new())?;
                if snap.schedules.is_empty() {
                    println!("no AI Office employees registered");
                } else {
                    for s in snap.schedules {
                        let sum = s.eval_summary.unwrap_or_default();
                        let cost = sum.avg_cost_micros as f64 / 1_000_000.0;
                        let dec = sum
                            .mean_decision_latency_ms
                            .map(|m| format!("{:.1}s", m as f64 / 1000.0))
                            .unwrap_or_else(|| "-".into());
                        let flag = if sum.kill_date_overdue {
                            " [KILL_DATE_OVERDUE]"
                        } else if sum.needs_improvement {
                            " [NEEDS_IMPROVEMENT]"
                        } else {
                            ""
                        };
                        println!(
                            "{:<20} runs={:<3} ok={}% revert={}% avg_cost=${:.4} dec_lat={}{}",
                            s.name, sum.total_runs, sum.success_rate_pct, sum.revert_rate_pct, cost, dec, flag
                        );
                    }
                }
            } else {
                let events = store.events_after(0)?;
                print!("{}", pao_host::stats::compute(&events));
            }
        }
        "impossible" => {
            let store = pao_store::Store::open(&dir.join("events.db"))?;
            match args.get(1).map(String::as_str) {
                Some("export") => print!("{}", store.render_impossible_markdown()?),
                _ => {
                    let entries = store.list_impossible_entries()?;
                    if entries.is_empty() {
                        println!("no impossible frontier entries recorded");
                    } else {
                        for e in entries {
                            println!(
                                "{}\t[{}]\t{}\t({} · attempts={})\tcheck={}",
                                e.id, e.status, e.title, e.model_or_runtime, e.attempts, e.failed_check
                            );
                        }
                    }
                }
            }
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}

fn account(args: &[String], dir: &std::path::Path) -> anyhow::Result<()> {
    let reg = pao_vault::Registry::new(dir);
    let e = |s: String| anyhow::anyhow!(s);
    match args.first().map(String::as_str) {
        Some("list") => {
            for a in reg.list().map_err(e)? {
                println!("{}\t{} ({})\t{}\t{}", a.id, a.service, a.alias, a.allowed_origins.join(","), a.purpose);
            }
        }
        Some("add") => {
            let id = args.get(1).ok_or_else(|| anyhow::anyhow!("missing <id>\n\n{USAGE}"))?.clone();
            let account = pao_vault::Account {
                id: id.clone(),
                service: flag(args, "--service")?.into(),
                alias: flag(args, "--alias")?.into(),
                purpose: flag(args, "--purpose")?.into(),
                allowed_origins: flags(args, "--origin").into_iter().map(String::from).collect(),
                username: flag(args, "--username")?.into(),
            };
            reg.upsert(account).map_err(e)?;
            use std::io::IsTerminal;
            let password = if std::io::stdin().is_terminal() {
                rpassword::prompt_password(format!("password for {id}: "))?
            } else {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                line.trim_end_matches(['\r', '\n']).to_string()
            };
            pao_vault::set_secret(dir, &id, &password).map_err(e)?;
            println!(
                "saved {id} (password in the encrypted vault, metadata in {})",
                dir.join("accounts.json").display()
            );
        }
        Some("import") => {
            let file = args.get(1).ok_or_else(|| anyhow::anyhow!("missing <file>"))?;
            let text = std::fs::read_to_string(file)?;
            let r = pao_vault::import(dir, &text).map_err(e)?;
            println!("imported {} account(s): {}", r.added.len(), r.added.join(", "));
            if !r.skipped.is_empty() {
                println!("skipped line(s) (need url, username, password): {:?}", r.skipped);
            }
            println!("The passwords are now encrypted in the vault. Delete the plain-text file: rm {file:?}");
        }
        Some("remove") => {
            let id = args.get(1).ok_or_else(|| anyhow::anyhow!("missing <id>"))?;
            reg.remove(id).map_err(e)?;
            println!("removed {id}");
        }
        _ => println!("{USAGE}"),
    }
    Ok(())
}

fn skill(args: &[String], dir: &std::path::Path) -> anyhow::Result<()> {
    let e = |s: String| anyhow::anyhow!(s);
    let id = || args.get(1).map(String::as_str).ok_or_else(|| anyhow::anyhow!("missing <id>\n\n{USAGE}"));
    match args.first().map(String::as_str) {
        Some("list") => {
            let r = pao_skills::Registry::load(dir).map_err(e)?;
            for s in r.skills.values() {
                let src = if s.builtin { "built-in" } else { "installed" };
                println!(
                    "{:<22} {:<8} {:<9} {}",
                    s.manifest.id,
                    s.manifest.version,
                    src,
                    s.manifest.allowed_tools.join(",")
                );
            }
            for w in r.warnings {
                eprintln!("warning: {w}");
            }
        }
        Some("show") => print!("{}", pao_skills::Registry::load(dir).map_err(e)?.load_text(id()?).map_err(e)?),
        Some("install") => {
            let m = pao_skills::install(dir, std::path::Path::new(id()?)).map_err(e)?;
            println!("installed {}@{}", m.id, m.version);
            println!(
                "allowed tools: {}",
                if m.allowed_tools.is_empty() { "none".into() } else { m.allowed_tools.join(", ") }
            );
            println!("depends on: {}", m.depends_on.join(", "));
        }
        Some("pin") => {
            pao_skills::pin(dir, id()?, args.get(2).map(String::as_str)).map_err(e)?;
            println!("pinned {} to {}", id()?, args.get(2).map(String::as_str).unwrap_or("built-in"));
        }
        Some("enable") => pao_skills::set_enabled(dir, id()?, true).map_err(e)?,
        Some("disable") => pao_skills::set_enabled(dir, id()?, false).map_err(e)?,
        _ => println!("{USAGE}"),
    }
    Ok(())
}
