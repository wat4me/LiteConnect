use lc_mcp::start_mcp_server;
use lc_ssh::SessionRegistry;
use serde_json::{Value, json};

#[tokio::test]
async fn mcp_http_gateway_enforces_bearer_auth_and_runs_builtin_tools()
-> Result<(), Box<dyn std::error::Error>> {
    let registry = SessionRegistry::spawn();
    let server = start_mcp_server(0, Some("secret-token-123".to_owned()), registry).await?;
    let status = server.status();
    assert!(status.running);

    let client = reqwest::Client::new();

    // 1. Missing bearer token must be rejected with 401.
    let unauth = client
        .post(&status.url)
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await?;
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Authorized `tools/list` returns built-in tools.
    let list_resp: Value = client
        .post(&status.url)
        .bearer_auth(&status.token)
        .json(&json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }))
        .send()
        .await?
        .json()
        .await?;
    let tools = list_resp["result"]["tools"]
        .as_array()
        .ok_or("missing tools array")?;
    assert!(tools.len() >= 12);
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "list_sessions",
        "disconnect",
        "exec",
        "list_jobs",
        "get_job",
        "cancel_job",
        "read_file",
        "write_file",
        "edit_file",
        "list_dir",
        "grep",
        "download_file",
        "upload_file",
        "classify_bash_command",
    ] {
        assert!(names.contains(&expected), "missing MCP tool `{expected}`");
    }

    // 2b. `list_jobs` returns an empty JSON array when no background jobs exist.
    let jobs_resp: Value = client
        .post(&status.url)
        .bearer_auth(&status.token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 22,
            "method": "tools/call",
            "params": { "name": "list_jobs", "arguments": {} }
        }))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(jobs_resp["result"]["isError"], false);
    assert_eq!(jobs_resp["result"]["content"][0]["text"], "[]");

    // 3. Call native tree-sitter-bash classifier via JSON-RPC `tools/call`.
    let call_resp: Value = client
        .post(&status.url)
        .bearer_auth(&status.token)
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "classify_bash_command",
                "arguments": { "command": "ls -la && rm -rf /tmp/foo" }
            }
        }))
        .send()
        .await?
        .json()
        .await?;
    assert_eq!(call_resp["result"]["isError"], false);
    let text = call_resp["result"]["content"][0]["text"]
        .as_str()
        .ok_or("missing tool output text")?;
    let parsed: Value = serde_json::from_str(text)?;
    assert_eq!(parsed["risk"], "destructive");

    server.stop();
    Ok(())
}
