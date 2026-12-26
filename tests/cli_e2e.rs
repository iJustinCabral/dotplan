use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use tempfile::tempdir;

fn dotplan_bin() -> &'static str {
    env!("CARGO_BIN_EXE_dotplan")
}

fn run_cli(cfg: &Path, args: &[&str]) -> Output {
    Command::new(dotplan_bin())
        .arg("--config")
        .arg(cfg)
        .args(args)
        .output()
        .expect("failed to execute dotplan binary")
}

#[test]
fn e2e_cli_lifecycle_context_card_rss_doctor_and_non_tty_safety() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.toml");
    let plan = dir.path().join("plan.txt");

    // 1. Bare `dotplan` in non-TTY must fast-fail cleanly without hanging
    let bare = run_cli(&cfg, &[]);
    assert!(!bare.status.success());
    let bare_err = String::from_utf8_lossy(&bare.stderr);
    assert!(bare_err.contains("not a TTY"));

    // 2. Non-interactive init
    let init = run_cli(
        &cfg,
        &[
            "init",
            "--plan-path",
            plan.to_str().unwrap(),
            "--login",
            "alice",
            "--name",
            "Alice",
            "--project",
            "Bench",
            "--yes",
        ],
    );
    assert!(
        init.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&init.stderr)
    );
    assert!(plan.exists());

    // 3. Author entries (`t`, `d`, `f`, `n`), `amend`, `undo`, `project`
    assert!(run_cli(&cfg, &["t", "Profile bench PSU"]).status.success());
    assert!(run_cli(&cfg, &["d", "Booted Pi 5"]).status.success());
    assert!(run_cli(&cfg, &["amend", "Booted Pi 5 cleanly"]).status.success());
    assert!(run_cli(&cfg, &["n", "Flat L1 cache beat fancy trees."]).status.success());
    assert!(run_cli(&cfg, &["f", "Profile bench PSU — 14W peak"]).status.success());
    assert!(run_cli(&cfg, &["t", "Wire overhead camera"]).status.success());

    // Check auto-sort (`*` -> `+` -> `-` -> note) via `show`
    let show = run_cli(&cfg, &["show"]);
    assert!(show.status.success());
    let plan_text = String::from_utf8_lossy(&show.stdout);
    let idx_done = plan_text.find("* Booted Pi 5 cleanly").unwrap();
    let idx_fix = plan_text.find("+ Profile bench PSU — 14W peak").unwrap();
    let idx_todo = plan_text.find("- Wire overhead camera").unwrap();
    assert!(idx_done < idx_fix && idx_fix < idx_todo);

    // 4. `status --json` and `context --json`
    let status = run_cli(&cfg, &["status", "--json"]);
    assert!(status.status.success());
    let status_json: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status_json["project"], "Bench");
    assert_eq!(status_json["open_count"], 1);

    let ctx = run_cli(&cfg, &["context", "--days", "7", "--json"]);
    assert!(ctx.status.success());
    let ctx_json: Value = serde_json::from_slice(&ctx.stdout).unwrap();
    assert_eq!(ctx_json["active_project"], "Bench");
    assert_eq!(ctx_json["open_count"], 1);
    assert_eq!(ctx_json["recent_notes"].as_array().unwrap().len(), 1);

    // 5. `card` generates a real 1200x675 PNG
    let card_path = dir.path().join("recap.png");
    let card = run_cli(
        &cfg,
        &[
            "card",
            "--theme",
            "amber",
            "--handle",
            "ssh alice@plan.dotplan.sh",
            "-o",
            card_path.to_str().unwrap(),
        ],
    );
    assert!(
        card.status.success(),
        "card failed: {}",
        String::from_utf8_lossy(&card.stderr)
    );
    let png_bytes = fs::read(&card_path).unwrap();
    assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));

    // 6. `rss` outputs valid RSS 2.0 XML
    let rss = run_cli(&cfg, &["rss", "--link", "https://example.com/plan.txt"]);
    assert!(rss.status.success());
    let rss_xml = String::from_utf8_lossy(&rss.stdout);
    assert!(rss_xml.contains("<rss version=\"2.0\">"));
    assert!(rss_xml.contains("Booted Pi 5 cleanly"));

    // 7. `doctor --json` passes with ok=true
    let doctor = run_cli(&cfg, &["doctor", "--json"]);
    assert!(doctor.status.success());
    let doc_json: Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(doc_json["ok"], true);
}

#[test]
fn e2e_mcp_stdio_pipe_roundtrip() {
    let dir = tempdir().unwrap();
    let cfg = dir.path().join("config.toml");
    let plan = dir.path().join("plan.txt");

    let init = run_cli(
        &cfg,
        &[
            "init",
            "--plan-path",
            plan.to_str().unwrap(),
            "--login",
            "agent",
            "--name",
            "Agent",
            "--project",
            "Workbench",
            "--yes",
        ],
    );
    assert!(init.status.success());

    let mut child = Command::new(dotplan_bin())
        .arg("--config")
        .arg(&cfg)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn dotplan mcp");

    {
        let stdin = child.stdin.as_mut().unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2024-11-05"}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"plan_done","arguments":{{"message":"Verified stdio MCP E2E"}}}}}}"#
        )
        .unwrap();
        writeln!(
            stdin,
            r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"plan_context","arguments":{{"days":7}}}}}}"#
        )
        .unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "mcp failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<Value> = stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "dotplan");
    assert_eq!(lines[1]["result"]["isError"], false);
    assert!(lines[2]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Verified stdio MCP E2E"));
}
