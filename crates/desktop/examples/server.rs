//! The MCP server on its own, for trying it out: `cargo run -p desktop --example server -- <dir>`.
//! It controls the desktop it runs on.
fn main() {
    let dir = std::env::args_os().nth(1).unwrap_or_else(|| ".".into());
    desktop::run_server(std::path::Path::new(&dir));
}
