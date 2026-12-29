// Prevents an extra console window on Windows in release.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

const HELP: &str = "\
Usage: termpeek [ADDRESS]

  termpeek                    open Termpeek
  termpeek user@host[:port]   open it and ask to connect; ssh:// links work too
  termpeek mcp                connect an AI agent (started by the agent itself)

  -h, --help                  show this text
  -V, --version               show the version";

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("mcp") => termpeek_app_lib::mcp::run(),
        Some("--version" | "-V") => println!("termpeek {}", env!("CARGO_PKG_VERSION")),
        Some("--help" | "-h") => println!("{HELP}"),
        _ => termpeek_app_lib::run(),
    }
}
