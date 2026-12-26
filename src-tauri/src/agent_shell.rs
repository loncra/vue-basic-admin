use std::env;
use std::path::{Component, PathBuf};
use std::process::Stdio;

use serde::Serialize;
use serde_json::{json, Value};
use tokio::process::Command;
use tokio::time::{timeout, Duration};

use crate::agent_fs_resolver::{AgentFsFuture, AgentFsResolver};
use crate::agent_fs_support::{
    command_under_root, map_virtual_root, optional_text, text, DispatchBody,
};
use crate::agent_journal;

const MAX_OUTPUT_CHARS: usize = 64 * 1024;
const MAX_TIMEOUT_MS: u64 = 120_000;
const POLICY_DENIED: &str = "POLICY_DENIED";
const BLOCKLIST: &[&str] = &[
    "format ",
    "rmdir /s",
    "del /f /s",
    "Remove-Item -Recurse",
    "Shutdown",
    "reg delete",
];

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellExecDto {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

enum ShellMode {
    #[cfg(windows)]
    Powershell,
    #[cfg(windows)]
    Cmd,
    #[cfg(not(windows))]
    Bash,
    #[cfg(not(windows))]
    Sh,
}

struct ShellLaunch {
    name: &'static str,
    program: String,
    mode: ShellMode,
}

pub struct ExecuteResolver;

impl AgentFsResolver for ExecuteResolver {
    fn operation(&self) -> &'static str {
        "execute"
    }

    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        Box::pin(execute(params, root))
    }
}

pub fn execute_shell_name() -> String {
    resolve_shell().name.to_string()
}

pub async fn run_restricted_shell(
    command: String,
    cwd: Option<String>,
    timeout_ms: u64,
    stdin: Option<String>,
    trusted: bool,
) -> Result<ShellExecDto, String> {
    run_shell(command, cwd, timeout_ms, stdin, trusted).await
}

async fn execute(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let command = map_virtual_root(&text(params, "command")?, root);
    command_under_root(&command, root)?;
    if command.split(['/', '\\']).any(agent_journal::is_journal_segment) {
        return Err("Session journal is reserved for the runtime".into());
    }
    let timeout_seconds = params.get("timeoutSeconds").and_then(Value::as_i64).unwrap_or(60).max(1);
    let stdin = optional_text(params, "stdin");
    let result = run_shell(command, Some(root.to_string()), timeout_seconds as u64 * 1000, stdin, true).await?;
    Ok(DispatchBody {
        execute_code: result.exit_code.to_string(),
        data: json!({
            "stdout": result.stdout,
            "stderr": result.stderr,
            "truncated": false
        }),
    })
}

async fn run_shell(command: String, cwd: Option<String>, timeout_ms: u64, stdin: Option<String>, trusted: bool) -> Result<ShellExecDto, String> {
    let timeout_ms = timeout_ms.clamp(1, MAX_TIMEOUT_MS);
    if command.trim().is_empty() {
        return Err("empty command".into());
    }
    if is_command_blocked(&command) {
        return Err(POLICY_DENIED.to_string());
    }
    let cwd = resolve_cwd_trusted(cwd.as_deref(), trusted)?;
    let shell = resolve_shell();
    let mut child = Command::new(&shell.program);
    child.args(shell_args(&shell.mode, &command));
    child.current_dir(&cwd).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = child.spawn().map_err(|error| format!("failed to spawn {}: {error}", shell.program))?;
    if let Some(input) = stdin {
        use tokio::io::AsyncWriteExt;
        let mut pipe = child.stdin.take().ok_or("stdin pipe missing")?;
        pipe.write_all(input.as_bytes()).await.map_err(|error| format!("failed to write stdin: {error}"))?;
    }
    let pid = child.id();
    match timeout(Duration::from_millis(timeout_ms), child.wait_with_output()).await {
        Ok(Ok(output)) => Ok(ShellExecDto {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: truncate_output(String::from_utf8_lossy(&output.stdout).into_owned(), MAX_OUTPUT_CHARS),
            stderr: truncate_output(String::from_utf8_lossy(&output.stderr).into_owned(), MAX_OUTPUT_CHARS),
        }),
        Ok(Err(error)) => Err(format!("command execution failed: {error}")),
        Err(_) => {
            if let Some(pid) = pid {
                kill_process_tree(pid).await;
            }
            Err(format!("execution timed out after {timeout_ms}ms"))
        }
    }
}

fn resolve_shell() -> ShellLaunch {
    #[cfg(windows)]
    {
        if on_path("powershell") {
            return ShellLaunch { name: "powershell", program: "powershell".to_string(), mode: ShellMode::Powershell };
        }
        return ShellLaunch { name: "cmd", program: env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".to_string()), mode: ShellMode::Cmd };
    }
    #[cfg(not(windows))]
    {
        if on_path("bash") {
            return ShellLaunch { name: "bash", program: "bash".to_string(), mode: ShellMode::Bash };
        }
        ShellLaunch { name: "sh", program: "sh".to_string(), mode: ShellMode::Sh }
    }
}

fn shell_args(mode: &ShellMode, command: &str) -> Vec<String> {
    match mode {
        #[cfg(windows)]
        ShellMode::Powershell => vec!["-NoProfile".to_string(), "-NonInteractive".to_string(), "-Command".to_string(), command.to_string()],
        #[cfg(windows)]
        ShellMode::Cmd => vec!["/c".to_string(), command.to_string()],
        #[cfg(not(windows))]
        ShellMode::Bash => vec!["-lc".to_string(), command.to_string()],
        #[cfg(not(windows))]
        ShellMode::Sh => vec!["-c".to_string(), command.to_string()],
    }
}

fn on_path(name: &str) -> bool {
    let Ok(path) = env::var("PATH") else { return false };
    env::split_paths(&path).any(|dir| dir.join(name).is_file() || dir.join(format!("{name}.exe")).is_file())
}

fn resolve_cwd_trusted(requested: Option<&str>, trusted: bool) -> Result<PathBuf, String> {
    let allow_root = user_home()?.canonicalize().map_err(|error| format!("failed to canonicalize HOME: {error}"))?;
    let cwd = match requested {
        Some(path) if !path.trim().is_empty() => PathBuf::from(path),
        _ => allow_root.clone(),
    };
    if cwd.components().any(|component| matches!(component, Component::ParentDir)) {
        return Err(POLICY_DENIED.to_string());
    }
    let canonical = cwd.canonicalize().map_err(|error| format!("invalid cwd: {error}"))?;
    if !trusted && !canonical.starts_with(&allow_root) {
        return Err(POLICY_DENIED.to_string());
    }
    Ok(canonical)
}

fn user_home() -> Result<PathBuf, String> {
    #[cfg(windows)]
    { env::var("USERPROFILE").map(PathBuf::from).map_err(|_| "USERPROFILE not set".to_string()) }
    #[cfg(not(windows))]
    { env::var("HOME").map(PathBuf::from).map_err(|_| "HOME not set".to_string()) }
}

fn is_command_blocked(command: &str) -> bool {
    let lower = command.to_lowercase();
    BLOCKLIST.iter().any(|blocked| lower.contains(&blocked.to_lowercase()))
}

fn truncate_output(value: String, max: usize) -> String {
    if value.len() <= max { value } else { value.chars().take(max).collect() }
}

#[cfg(windows)]
async fn kill_process_tree(pid: u32) {
    let _ = Command::new("taskkill").args(["/F", "/T", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
}

#[cfg(not(windows))]
async fn kill_process_tree(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
}
