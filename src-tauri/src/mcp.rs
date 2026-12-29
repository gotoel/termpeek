//! `termpeek-app mcp`: the MCP server an AI agent starts (stdio, one JSON-RPC
//! message per line). It holds no state and no secrets; every tool call goes to
//! the running Termpeek through its socket ([`crate::agent`]).

use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::agent::{Answer, Request};
use crate::registry::lock;

const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_MESSAGE: u64 = 1024 * 1024;

const INSTRUCTIONS: &str = "Termpeek is the user's SSH client. These tools open terminals on the user's saved servers inside Termpeek, where the user watches everything you type and can stop you. Prefer them over running ssh yourself. Never type a password: if a command asks for one, tell the user to type it in the Termpeek tab.";

fn tools() -> Value {
    let terminal = json!({"type": "string", "description": "The terminal id from open_terminal"});
    let tool =
        |name: &str, description: &str, properties: Value, required: Value, read_only: bool| {
            json!({
                "name": name,
                "description": description,
                "inputSchema": {"type": "object", "properties": properties, "required": required},
                "annotations": {"readOnlyHint": read_only, "openWorldHint": true},
            })
        };
    json!([
        tool("list_servers", "List the user's saved SSH servers.", json!({}), json!([]), true),
        tool("open_terminal", "Open a terminal on a saved server, as a tab the user sees. The user may be asked to allow it first. Returns a terminal id.",
            json!({"server": {"type": "string", "description": "Name from list_servers"}}), json!(["server"]), false),
        tool("run_command", "Type one command line into a terminal, press Enter, wait until the prompt is back and return the output.",
            json!({"terminal": terminal, "command": {"type": "string"}, "timeout_seconds": {"type": "integer", "description": "Default 60, at most 600. The command goes on after that."}}),
            json!(["terminal", "command"]), false),
        tool("send_keys", "Type text and press keys in a terminal, for programs that ask something or to stop one. Returns what changed.",
            json!({"terminal": terminal, "text": {"type": "string"}, "keys": {"type": "array", "items": {"type": "string"}, "description": "Pressed after the text: enter, tab, escape, up, down, ctrl+c ..."}}),
            json!(["terminal"]), false),
        tool("read_terminal", "Read the last lines of a terminal.",
            json!({"terminal": terminal, "lines": {"type": "integer", "description": "Default 100"}}), json!(["terminal"]), true),
        tool("list_terminals", "List the terminals you have open.", json!({}), json!([]), true),
        tool("close_terminal", "Close a terminal you opened.", json!({"terminal": terminal}), json!(["terminal"]), false),
    ])
}

/// The answer to a message, or `None` for a notification. `call` runs a tool.
fn handle(msg: &Value, call: &dyn Fn(&str, Value) -> Answer) -> Option<Value> {
    let id = msg.get("id").filter(|i| !i.is_null())?.clone();
    let method = msg.get("method").and_then(Value::as_str)?;
    let params = msg.get("params").cloned().unwrap_or_default();
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = PROTOCOLS
                .iter()
                .find(|p| **p == asked)
                .unwrap_or(&PROTOCOLS[0]);
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "termpeek", "title": "Termpeek", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let a = call(
                params["name"].as_str().unwrap_or_default(),
                params["arguments"].clone(),
            );
            json!({"content": [{"type": "text", "text": a.text}], "isError": !a.ok})
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}),
            )
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(unix)]
fn ask_termpeek(socket: &std::path::Path, r: &Request) -> Answer {
    use std::io::{BufReader, Read};
    let fail = |t: &str| Answer {
        ok: false,
        text: t.into(),
    };
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket) else {
        return fail("Termpeek is not running, or AI agent control is off. Ask the user to open Termpeek and switch it on in Settings, AI agents.");
    };
    let Ok(mut line) = serde_json::to_vec(r) else {
        return fail("The request could not be sent.");
    };
    line.push(b'\n');
    if line.len() > crate::agent::MAX_REQUEST {
        return fail("The request is too long.");
    }
    let mut out = String::new();
    if s.write_all(&line).is_err()
        || BufReader::new(s.take(MAX_MESSAGE))
            .read_line(&mut out)
            .is_err()
    {
        return fail("Termpeek did not answer.");
    }
    serde_json::from_str(&out)
        .unwrap_or_else(|_| fail("Agent control was switched off, or Termpeek was closed."))
}

#[cfg(not(unix))]
fn ask_termpeek(_: &std::path::Path, _: &Request) -> Answer {
    Answer {
        ok: false,
        text: "AI agent control is not available on this system yet.".into(),
    }
}

/// Runs until the agent closes standard input.
pub fn run() {
    let Ok(cfg) = crate::app::AppConfig::for_os() else {
        eprintln!("termpeek: no config folder");
        std::process::exit(1);
    };
    let socket = Arc::new(cfg.config_dir.join(crate::agent::SOCKET));
    let client = uuid::Uuid::new_v4().to_string();
    let name = Arc::new(Mutex::new(String::from("AI agent")));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let mut input = std::io::stdin().lock();
    loop {
        let mut line = Vec::new();
        match std::io::Read::take(&mut input, MAX_MESSAGE).read_until(b'\n', &mut line) {
            Ok(n) if n > 0 => {}
            _ => return,
        }
        let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if msg["method"] == "initialize" {
            let info = &msg["params"]["clientInfo"];
            if let Some(n) = info["title"].as_str().or(info["name"].as_str()) {
                *lock(&name) = crate::agent::clean_name(n);
            }
        }
        let (socket, client, name, out) =
            (socket.clone(), client.clone(), name.clone(), out.clone());
        let work = move || {
            let call = |tool: &str, args: Value| {
                let name = lock(&name).clone();
                ask_termpeek(
                    &socket,
                    &Request {
                        client: client.clone(),
                        name,
                        tool: tool.into(),
                        args,
                    },
                )
            };
            if let Some(answer) = handle(&msg, &call) {
                let mut out = lock(&out);
                let _ = writeln!(out, "{answer}").and_then(|()| out.flush());
            }
        };
        // A tool can take minutes; other messages must not wait for it.
        std::thread::spawn(work);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaks_mcp() {
        let call = |t: &str, a: Value| Answer {
            ok: t == "good",
            text: a["x"].to_string(),
        };
        let ask = |m: Value| handle(&m, &call);
        let r = ask(json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(r["id"], 0);
        let r = ask(json!({"id":"a","method":"initialize","params":{"protocolVersion":"1999"}}))
            .unwrap();
        assert_eq!(r["result"]["protocolVersion"], PROTOCOLS[0]);
        assert!(ask(json!({"method":"notifications/initialized"})).is_none());
        assert!(ask(json!({"id":1,"result":{}})).is_none());
        let r = ask(json!({"id":1,"method":"tools/list"})).unwrap();
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 7);
        let r =
            ask(json!({"id":1,"method":"tools/call","params":{"name":"good","arguments":{"x":1}}}))
                .unwrap();
        assert_eq!(r["result"]["content"][0]["text"], "1");
        assert_eq!(r["result"]["isError"], false);
        let r = ask(json!({"id":1,"method":"tools/call","params":{"name":"bad"}})).unwrap();
        assert_eq!(r["result"]["isError"], true);
        assert_eq!(
            ask(json!({"id":1,"method":"x"})).unwrap()["error"]["code"],
            -32601
        );
    }
}
