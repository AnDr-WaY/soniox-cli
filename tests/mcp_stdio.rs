//! End-to-end MCP stdio smoke: spawn `soniox mcp serve` hermetically
//! (forced config backend + temp config dir, no SONIOX_API_KEY), drive the
//! JSON-RPC handshake, and assert stdout carries only JSON-RPC lines.

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

#[test]
fn mcp_stdio_handshake_and_auth_status() {
    let dir = std::env::temp_dir().join(format!("soniox-mcp-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_soniox"))
        .args(["mcp", "serve"])
        .env("SONIOX_FORCE_CONFIG_BACKEND", "1")
        .env("SONIOX_CONFIG_DIR", &dir)
        .env_remove("SONIOX_API_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let stdout = BufReader::new(child.stdout.take().unwrap());

    let requests = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"soniox_auth_status","arguments":{}}}"#,
    ];
    for r in requests {
        writeln!(stdin, "{r}").unwrap();
    }
    stdin.flush().unwrap();
    drop(stdin);

    let mut responses: Vec<serde_json::Value> = Vec::new();
    for line in stdout.lines() {
        let line = line.unwrap();
        if line.trim().is_empty() {
            continue;
        }
        // Every stdout line must be a JSON-RPC message (protocol-only stdout).
        responses.push(serde_json::from_str(&line).unwrap_or_else(|e| panic!("non-JSON stdout line {line:?}: {e}")));
    }
    let status = child.wait().unwrap();
    assert!(status.success(), "exit status {status}");
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(responses.len(), 3, "notification must not get a reply: {responses:?}");
    assert_eq!(responses[0]["id"], 1);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "soniox-cli");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 4);
    assert_eq!(responses[2]["id"], 3);
    let sc = &responses[2]["result"]["structuredContent"];
    assert_eq!(sc["authenticated"], false);
    assert_eq!(sc["source"], serde_json::Value::Null);
}