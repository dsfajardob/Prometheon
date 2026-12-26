#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `prometheon-tool`: how a running agent calls the app's tools.
//!
//! - `prometheon-tool mcp` serves MCP over stdio for a CLI that starts it as an MCP server.
//! - `prometheon-tool <submit|ask|ask-user|save-artifact|get-artifact|list-templates|
//!   fill-template|make-picture|ask-for-picture|save-asset> ['<json>']` calls one tool; the JSON
//!   arguments come from the argument or, without one, from stdin.
//! - `prometheon-tool plugin <plugin id> <tool> ['<json>']` calls one tool of a plugin that is on
//!   for this node, through the daemon; the JSON arguments come the same way.
//!
//! The run ticket and the endpoint come only from the environment, never from the command line.

use std::{
    io::{Read, Write},
    process::ExitCode,
};

use flow_harnesses::tool_transport::{
    TICKET_VAR, URL_VAR,
    mcp::run_stdio_bridge,
    path_helper::{check_plugin_ids, run_helper_command, run_plugin_command},
};

fn main() -> ExitCode {
    let (Ok(ticket), Ok(url)) = (std::env::var(TICKET_VAR), std::env::var(URL_VAR)) else {
        eprintln!(
            "prometheon-tool runs only inside a Prometheon agent run ({TICKET_VAR} and {URL_VAR} are not set)"
        );
        return ExitCode::from(2);
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or_default();
    if command == "mcp" {
        let stdin = std::io::stdin();
        return match run_stdio_bridge(&url, &ticket, stdin.lock(), std::io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("prometheon-tool mcp: {err}");
                ExitCode::FAILURE
            }
        };
    }
    let plugin = command == "plugin";
    let arg = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    // The ids are checked before stdin is read, so a bad call never waits for input.
    if let Some(Err(usage)) = plugin.then(|| check_plugin_ids(arg(1), arg(2))) {
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    let json_at = if plugin { 3 } else { 1 };
    let args_json = match args.get(json_at) {
        Some(json) => json.clone(),
        None => {
            let mut buf = String::new();
            if std::io::stdin().read_to_string(&mut buf).is_err() {
                buf.clear();
            }
            buf
        }
    };
    let (code, text) = if plugin {
        run_plugin_command(arg(1), arg(2), &args_json, &url, &ticket)
    } else {
        run_helper_command(command, &args_json, &url, &ticket)
    };
    if code == 0 {
        let _ = writeln!(std::io::stdout(), "{text}");
    } else {
        let _ = writeln!(std::io::stderr(), "{text}");
    }
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
