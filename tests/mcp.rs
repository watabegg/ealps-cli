use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[test]
fn clean_install_can_discover_tools_before_login() {
    let tmp = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ealps"))
        .args(["mcp", "serve"])
        .env_clear()
        .env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .env("XDG_CONFIG_HOME", tmp.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut call = |id: u32, method: &str, params: Value| -> Value {
        let mut msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        if id != 0 {
            msg["id"] = json!(id)
        }
        writeln!(stdin, "{msg}").unwrap();
        if id == 0 {
            return Value::Null;
        }
        let response: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(response["id"], id);
        response["result"].clone()
    };
    call(
        1,
        "initialize",
        json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
    );
    call(0, "notifications/initialized", json!({}));
    let tools = call(2, "tools/list", json!({}));
    let mut names: Vec<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "ealps_activities",
            "ealps_assignment_status",
            "ealps_assignments",
            "ealps_auth_status",
            "ealps_courses",
            "ealps_login",
            "ealps_quiz_status"
        ]
    );
    let result = call(
        3,
        "tools/call",
        json!({"name":"ealps_assignments","arguments":{}}),
    );
    assert_eq!(result["isError"], true);
    assert_eq!(result["content"][0]["text"], "login_required");
    drop(stdin);
    assert!(child.wait().unwrap().success());
}
