//! esctl — command-line client for eswm's native control socket.
//!
//! One JSON line in, one JSON line out, printed pretty. This replaces the
//! old hyprctl-compat layer wholesale: eswm speaks exactly one control
//! dialect — its own. (Tacit migrates onto this; e13s03.)
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

const USAGE: &str = "\
esctl — talk to the running eswm compositor

usage:
  esctl state                        full compositor snapshot (JSON)
  esctl windows                      list windows (JSON array)
  esctl focus <id>                   focus window <id> (switches workspace if needed)
  esctl close <id>                   ask window <id> to close
  esctl minimize <id> [set|unset]    minimize (or restore) window <id>
  esctl workspaces                   list workspaces (JSON array)
  esctl workspace <id>               switch to workspace <id>
  esctl outputs                      list outputs (JSON array)
  esctl output <name>                focus the named output
  esctl reload                       re-execute the Lua config
  esctl quit                         ask the compositor to exit (graceful, like the quit keybind)
  esctl cmd <native-cmd> [json]      raw passthrough, e.g. esctl cmd window.move '{\"id\":1,\"workspace\":2}'

socket: $XDG_RUNTIME_DIR/eswm-<TACIT_COMP_SOCKET|eswm-test>.sock";

/// The control socket path, mirroring `control::socket_path` in the
/// compositor: same env names, same defaults, same answer.
fn socket_path() -> PathBuf {
    let socket = std::env::var("TACIT_COMP_SOCKET").unwrap_or_else(|_| "eswm-test".into());
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| {
        let uid = unsafe { libc::getuid() };
        format!("/run/user/{uid}")
    });
    PathBuf::from(runtime).join(format!("eswm-{socket}.sock"))
}

/// Map CLI arguments to a native control command. Pure, so the mapping is
/// testable without a running compositor.
fn plan(args: &[String]) -> Result<(String, serde_json::Value), String> {
    let parse_id = |s: &String| -> Result<u64, String> {
        s.parse::<u64>()
            .map_err(|_| format!("expected a numeric window id, got '{s}'"))
    };
    match args.first().map(String::as_str) {
        None => Err(USAGE.into()),
        Some("state") => Ok(("state".into(), serde_json::json!({}))),
        Some("windows") => Ok(("window.list".into(), serde_json::json!({}))),
        Some("workspaces") => Ok(("workspace.list".into(), serde_json::json!({}))),
        Some("outputs") => Ok(("output.list".into(), serde_json::json!({}))),
        Some("output") => {
            let name = args.get(1).ok_or("usage: esctl output <name>")?;
            Ok((
                "output.focus".into(),
                serde_json::json!({"name": name}),
            ))
        }
        Some("reload") => Ok(("config.reload".into(), serde_json::json!({}))),
        Some("quit") => Ok(("session.quit".into(), serde_json::json!({}))),
        Some("focus") => {
            let raw = args.get(1).ok_or("usage: esctl focus <id>")?;
            Ok(("window.focus".into(), serde_json::json!({"id": parse_id(raw)?})))
        }
        Some("close") => {
            let raw = args.get(1).ok_or("usage: esctl close <id>")?;
            Ok(("window.close".into(), serde_json::json!({"id": parse_id(raw)?})))
        }
        Some("minimize") => {
            let raw = args.get(1).ok_or("usage: esctl minimize <id> [set|unset]")?;
            let mut payload = serde_json::json!({"id": parse_id(raw)?});
            match args.get(2).map(String::as_str) {
                None => {}
                Some("set") => payload["minimized"] = serde_json::json!(true),
                Some("unset") => payload["minimized"] = serde_json::json!(false),
                Some(other) => return Err(format!("expected set, unset, or a window id; got '{other}'")),
            }
            Ok(("window.minimize".into(), payload))
        }
        Some("workspace") => {
            let raw = args.get(1).ok_or("usage: esctl workspace <id>")?;
            Ok(("workspace.focus".into(), serde_json::json!({"id": parse_id(raw)?})))
        }
        Some("cmd") => {
            let cmd = args.get(1).ok_or("usage: esctl cmd <native-cmd> [json-args]")?;
            let payload = args.get(2).map(String::as_str).unwrap_or("{}");
            let value: serde_json::Value = serde_json::from_str(payload)
                .map_err(|err| format!("invalid JSON args: {err}"))?;
            Ok((cmd.clone(), value))
        }
        Some("--help") | Some("-h") | Some("help") => Err(USAGE.into()),
        Some(other) => Err(format!("unknown command '{other}'\n\n{USAGE}")),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("--help" | "-h" | "help")) {
        println!("{USAGE}");
        return;
    }
    let (cmd, payload) = match plan(&args) {
        Ok(plan) => plan,
        Err(usage) => {
            eprintln!("{usage}");
            std::process::exit(2);
        }
    };
    let path = socket_path();
    let mut stream = match UnixStream::connect(&path) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!(
                "esctl: cannot connect to {} ({err}); is eswm running on this socket?",
                path.display()
            );
            std::process::exit(1);
        }
    };
    let request = serde_json::json!({"id": 1, "cmd": cmd, "args": payload});
    if writeln!(stream, "{request}").is_err() {
        eprintln!("esctl: failed to write request");
        std::process::exit(1);
    }
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    match reader.read_line(&mut line) {
        Ok(0) | Err(_) => {
            eprintln!("esctl: compositor did not respond");
            std::process::exit(1);
        }
        Ok(_) => {}
    }
    let reply: serde_json::Value = match serde_json::from_str(line.trim()) {
        Ok(value) => value,
        Err(err) => {
            eprintln!("esctl: unparseable reply: {err}");
            std::process::exit(1);
        }
    };
    if let Some(message) = reply.get("error").and_then(|e| e.as_str()) {
        eprintln!("esctl: {message}");
        std::process::exit(1);
    }
    match reply.get("ok") {
        Some(value) => println!(
            "{}",
            serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
        ),
        None => {
            eprintln!("esctl: unexpected reply: {reply}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn plan_maps_native_commands() {
        assert_eq!(
            plan(&args(&["windows"])).unwrap(),
            ("window.list".into(), serde_json::json!({}))
        );
        assert_eq!(
            plan(&args(&["focus", "7"])).unwrap(),
            ("window.focus".into(), serde_json::json!({"id": 7}))
        );
        assert_eq!(
            plan(&args(&["close", "7"])).unwrap(),
            ("window.close".into(), serde_json::json!({"id": 7}))
        );
        assert_eq!(
            plan(&args(&["minimize", "7"])).unwrap(),
            ("window.minimize".into(), serde_json::json!({"id": 7})),
            "bare minimize toggles, like the Super+M keybind"
        );
        assert_eq!(
            plan(&args(&["minimize", "7", "unset"])).unwrap(),
            ("window.minimize".into(), serde_json::json!({"id": 7, "minimized": false}))
        );
        assert_eq!(
            plan(&args(&["workspace", "3"])).unwrap(),
            ("workspace.focus".into(), serde_json::json!({"id": 3}))
        );
        assert_eq!(
            plan(&args(&["cmd", "window.move", "{\"id\":1}"])).unwrap(),
            ("window.move".into(), serde_json::json!({"id": 1}))
        );
        assert_eq!(
            plan(&args(&["output", "eDP-1"])).unwrap(),
            ("output.focus".into(), serde_json::json!({"name": "eDP-1"}))
        );
        assert_eq!(
            plan(&args(&["reload"])).unwrap(),
            ("config.reload".into(), serde_json::json!({}))
        );
        assert_eq!(
            plan(&args(&["quit"])).unwrap(),
            ("session.quit".into(), serde_json::json!({}))
        );
    }

    #[test]
    fn plan_rejects_garbage() {
        assert!(plan(&args(&[])).is_err());
        assert!(plan(&args(&["focus"])).is_err());
        assert!(plan(&args(&["focus", "abc"])).is_err());
        assert!(plan(&args(&["hyprctl"])).is_err(), "no foreign dialects here");
        assert!(plan(&args(&["cmd", "window.list", "not json"])).is_err());
    }
}
