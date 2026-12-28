//! Shared OS service & timer plumbing for `local` (Cuprate daemon) and
//! `watch` (background watch-only sync).
//!
//! Centralizes timeout-bounded `systemctl --user`, `launchctl`, and
//! `schtasks` execution, network allowlisting, control-character and
//! `cmd.exe` argument validation, systemd `ExecStart` quoting, and XML
//! escaping behind one module.

use std::path::PathBuf;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
use std::process::{Command, Stdio};
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
use std::time::Duration;

/// How long one OS service-manager call may take before it is killed. A
/// manager that is not answering must not hang its caller: a call from the
/// event loop would freeze the TUI with the terminal still in raw mode.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
const COMMAND_WAIT: Duration = Duration::from_secs(10);

/// User systemd unit directory (`$XDG_CONFIG_HOME/systemd/user` or
/// `~/.config/systemd/user`).
#[allow(dead_code)]
pub fn systemd_user_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            crate::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".config")
        });
    base.join("systemd").join("user")
}

/// Allowlist valid Monero network names for generated OS unit/script files.
pub fn validate_network(network: &str) -> Result<&'static str, String> {
    match network.trim().to_ascii_lowercase().as_str() {
        "mainnet" => Ok("mainnet"),
        "stagenet" => Ok("stagenet"),
        "testnet" => Ok("testnet"),
        other => Err(format!(
            "invalid network {other:?} — expected mainnet, stagenet, or testnet"
        )),
    }
}

/// Reject `\r`, `\n`, and `\0` in any value embedded into an OS service/timer
/// unit, plist, or script.
pub fn reject_control_chars(label: &str, value: &str) -> Result<(), String> {
    if value.contains(['\r', '\n', '\0']) {
        return Err(format!(
            "{label} contains forbidden control characters (CR, LF, or NUL)"
        ));
    }
    Ok(())
}

/// Reject characters that `cmd.exe` interprets specially in `.cmd` scripts.
#[allow(dead_code)]
pub fn validate_cmd_arg(label: &str, value: &str) -> Result<(), String> {
    reject_control_chars(label, value)?;
    if value.contains(['"', '%', '!', '&', '|', '<', '>', '^']) {
        return Err(format!("{label} contains forbidden cmd.exe metacharacters"));
    }
    Ok(())
}

/// Run `program <args>` with a hard deadline so a wedged OS service manager
/// cannot hang the caller.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
pub fn run_with_timeout(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let shown = format!("{program} {}", args.join(" "));
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{shown}: {e}"))?;
    // Both pipes are drained on their own threads: a full pipe would
    // otherwise deadlock the wait below, and this wait has a deadline.
    let out_reader = child.stdout.take().map(read_pipe);
    let err_reader = child.stderr.take().map(read_pipe);
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                // Killing closes the pipes, so the reader threads finish on
                // their own; a wedged service manager is not worth waiting for.
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{shown}: no answer after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{shown}: {e}"));
            }
        }
    };
    let stdout = out_reader.and_then(|t| t.join().ok()).unwrap_or_default();
    let stderr = err_reader.and_then(|t| t.join().ok()).unwrap_or_default();
    if !status.success() {
        let err = stderr.trim().to_string();
        return Err(if err.is_empty() {
            format!("{shown}: exited {status}")
        } else {
            err
        });
    }
    Ok(stdout.trim().to_string())
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows", test))]
fn read_pipe(mut pipe: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = pipe.read_to_string(&mut text);
        text
    })
}

/// Run `systemctl --user <args>` with a 10-second deadline so a wedged D-Bus
/// session cannot hang the caller.
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
pub fn systemctl(args: &[&str]) -> Result<String, String> {
    let mut full = Vec::with_capacity(args.len() + 1);
    full.push("--user");
    full.extend_from_slice(args);
    run_with_timeout("systemctl", &full, COMMAND_WAIT)
}

/// Run `launchctl <args>` on macOS with a 10-second deadline.
#[cfg(target_os = "macos")]
pub fn launchctl(args: &[&str]) -> Result<String, String> {
    run_with_timeout("launchctl", args, COMMAND_WAIT)
}

/// Run `schtasks <args>` on Windows with a 10-second deadline.
#[cfg(target_os = "windows")]
pub fn schtasks(args: &[&str]) -> Result<String, String> {
    run_with_timeout("schtasks", args, COMMAND_WAIT)
}

/// Quote one `ExecStart` / `Environment` word the way systemd reads it. A `%`
/// starts a specifier and a `$` an environment variable, so both are doubled;
/// the quotes keep spaces inside one argument. Rejects `\r`, `\n`, and `\0`
/// so untrusted input cannot inject additional directives into a unit file.
#[cfg(any(target_os = "linux", test))]
pub fn exec_arg(word: &str) -> Result<String, String> {
    reject_control_chars("systemd argument", word)?;
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    Ok(format!("\"{escaped}\""))
}

/// Escape XML special characters for launchd plists and Windows toast XML.
pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exec_arg_escapes_systemd_specials_and_rejects_controls() {
        assert_eq!(
            exec_arg(r#"/opt/my app/$HOME/%u/"x""#).unwrap(),
            r#""/opt/my app/$$HOME/%%u/\"x\"""#
        );
        assert!(exec_arg("ok\nExecStart=/bin/sh").is_err());
        assert!(exec_arg("ok\rbad").is_err());
        assert!(exec_arg("ok\0bad").is_err());
    }

    #[test]
    fn validate_network_only_allows_known_networks() {
        assert_eq!(validate_network("Mainnet").unwrap(), "mainnet");
        assert_eq!(validate_network("stagenet").unwrap(), "stagenet");
        assert_eq!(validate_network("TESTNET").unwrap(), "testnet");
        assert!(validate_network("mainnet\nExecStart=/bin/evil").is_err());
        assert!(validate_network("../etc").is_err());
        assert!(validate_network("").is_err());
    }

    #[test]
    fn validate_cmd_arg_rejects_shell_metacharacters() {
        assert!(validate_cmd_arg("path", r"C:\Users\alice\xmrtui.exe").is_ok());
        assert!(validate_cmd_arg("url", "http://127.0.0.1:18081").is_ok());
        for bad in [
            "a\"b", "a%PATH%b", "a!VAR!b", "a&calc", "a|calc", "a<in", "a>out", "a^b", "a\nb",
            "a\rb", "a\0b",
        ] {
            assert!(
                validate_cmd_arg("arg", bad).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }

    #[test]
    fn xml_escape_handles_all_five_entities() {
        assert_eq!(
            xml_escape("a&b<c>d\"e'f"),
            "a&amp;b&lt;c&gt;d&quot;e&apos;f"
        );
    }
}
