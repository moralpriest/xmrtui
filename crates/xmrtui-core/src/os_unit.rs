//! Shared OS service & timer plumbing for `local` (Cuprate daemon) and
//! `watch` (background watch-only sync).
//!
//! Centralizes `systemctl --user` (with a hard timeout so a wedged user bus
//! never freezes the TUI), `launchctl`, `schtasks`, systemd `ExecStart`
//! quoting, and XML escaping behind one module and a testable
//! [`CommandRunner`] seam.

use std::path::PathBuf;
use std::process::Command;
#[cfg(any(target_os = "linux", test))]
use std::{process::Stdio, time::Duration};

/// How long one `systemctl` call may take before it is killed. A user
/// manager that is not answering must not hang its caller: a call from the
/// event loop would freeze the TUI with the terminal still in raw mode.
#[cfg(any(target_os = "linux", test))]
const SYSTEMCTL_WAIT: Duration = Duration::from_secs(10);

/// Seam for invoking OS service managers (`systemctl`, `launchctl`,
/// `schtasks`). Production code uses [`SystemRunner`]; tests substitute a
/// fake adapter.
#[allow(dead_code)]
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String>;
}

/// Default production adapter that shells out to the host OS.
#[allow(dead_code)]
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let shown = format!("{program} {}", args.join(" "));
        let out = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("{shown}: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                format!("{shown}: exited {}", out.status)
            } else {
                err
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

/// User systemd unit directory (`$XDG_CONFIG_HOME/systemd/user` or
/// `~/.config/systemd/user`).
#[allow(dead_code)]
pub fn systemd_user_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("systemd").join("user")
}

/// Run `systemctl --user <args>` with a 10-second deadline so a wedged D-Bus
/// session cannot hang the caller.
#[cfg(any(target_os = "linux", test))]
pub fn systemctl(args: &[&str]) -> Result<String, String> {
    let shown = format!("systemctl --user {}", args.join(" "));
    let mut child = Command::new("systemctl")
        .arg("--user")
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
    let deadline = std::time::Instant::now() + SYSTEMCTL_WAIT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                // Killing closes the pipes, so the reader threads finish on
                // their own; a wedged bus is not worth waiting for.
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{shown}: no answer after {}s",
                    SYSTEMCTL_WAIT.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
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

#[cfg(any(target_os = "linux", test))]
fn read_pipe(mut pipe: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        let _ = pipe.read_to_string(&mut text);
        text
    })
}

/// Run `launchctl <args>` on macOS.
#[cfg(target_os = "macos")]
pub fn launchctl(args: &[&str]) -> Result<String, String> {
    SystemRunner.run("launchctl", args)
}

/// Run `schtasks <args>` on Windows.
#[cfg(target_os = "windows")]
pub fn schtasks(args: &[&str]) -> Result<String, String> {
    SystemRunner.run("schtasks", args)
}

/// Quote one `ExecStart` word the way systemd reads it. A `%` starts a
/// specifier and a `$` an environment variable, so both are doubled; the
/// quotes keep spaces inside one argument.
#[cfg(any(target_os = "linux", test))]
pub fn exec_arg(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    format!("\"{escaped}\"")
}

/// Escape XML special characters for launchd plists and Windows toast XML.
pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeRunner(Result<String, String>);
    impl CommandRunner for FakeRunner {
        fn run(&self, _program: &str, _args: &[&str]) -> Result<String, String> {
            self.0.clone()
        }
    }

    #[test]
    fn exec_arg_escapes_systemd_specials() {
        assert_eq!(
            exec_arg(r#"/opt/my app/$HOME/%u/"x""#),
            r#""/opt/my app/$$HOME/%%u/\"x\"""#
        );
    }

    #[test]
    fn xml_escape_handles_all_five_entities() {
        assert_eq!(
            xml_escape("a&b<c>d\"e'f"),
            "a&amp;b&lt;c&gt;d&quot;e&apos;f"
        );
    }

    #[test]
    fn fake_runner_satisfies_command_runner_seam() {
        let ok = FakeRunner(Ok("active".into()));
        assert_eq!(ok.run("systemctl", &["is-active"]).unwrap(), "active");
        let err = FakeRunner(Err("boom".into()));
        assert_eq!(err.run("systemctl", &["is-active"]).unwrap_err(), "boom");
    }
}
