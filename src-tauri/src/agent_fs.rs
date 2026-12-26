use std::fs;

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::agent_file::{
    DeleteResolver, DownloadResolver, EditResolver, ExistsResolver, GlobResolver, GrepResolver, LsResolver,
    MoveResolver, ReadResolver, UploadResolver, WriteResolver,
};
use crate::agent_fs_resolver::AgentFsResolver;
use crate::agent_fs_support::{DispatchBody, WORKSPACE_ROOT};
use crate::agent_journal::{JournalCasResolver, JournalListResolver, JournalReadAllResolver, JournalReadResolver};
use crate::agent_shell::{self, ExecuteResolver, ShellExecDto};

static RESOLVERS: &[&dyn AgentFsResolver] = &[
    &LsResolver,
    &ReadResolver,
    &WriteResolver,
    &EditResolver,
    &GrepResolver,
    &GlobResolver,
    &UploadResolver,
    &DownloadResolver,
    &DeleteResolver,
    &MoveResolver,
    &ExistsResolver,
    &ExecuteResolver,
    &JournalReadResolver,
    &JournalReadAllResolver,
    &JournalListResolver,
    &JournalCasResolver,
];

#[tauri::command]
pub async fn agent_fs(
    app: AppHandle,
    operation: String,
    params: Value,
    scope: String,
    base: Option<String>,
    root: String,
) -> Result<Value, String> {
    let effective_roots = resolve_roots(&app, &scope, &base, &root)?;
    let prefix = if scope == "store" { "/" } else { WORKSPACE_ROOT };
    let result = dispatch(&operation, &params, &effective_roots, prefix).await;
    Ok(match result {
        Ok(body) => success(&body.execute_code, body.data),
        Err(message) => failure(&message),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfo {
    pub execute_shell: String,
    pub client_home: String,
}

#[tauri::command]
pub fn system_info(app: AppHandle) -> Result<SystemInfo, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|error| error.to_string())?;
    Ok(SystemInfo {
        execute_shell: agent_shell::execute_shell_name(),
        client_home: home.to_string_lossy().to_string(),
    })
}

#[tauri::command]
pub fn device_fingerprint() -> Result<String, String> {
    machine_uid::get().map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn run_restricted_shell(
    command: String,
    cwd: Option<String>,
    timeout_ms: u64,
    stdin: Option<String>,
    trusted_cwd: Option<bool>,
) -> Result<ShellExecDto, String> {
    agent_shell::run_restricted_shell(command, cwd, timeout_ms, stdin, trusted_cwd.unwrap_or(false)).await
}

async fn dispatch(operation: &str, params: &Value, roots: &[String], prefix: &str) -> Result<DispatchBody, String> {
    let root = roots.first().ok_or("工作空间未配置目录")?;
    let resolver = RESOLVERS
        .iter()
        .copied()
        .find(|item| item.operation().eq_ignore_ascii_case(operation))
        .ok_or_else(|| format!("未知文件系统操作 [{operation}]"))?;
    resolver.resolve(params, root, prefix).await
}

fn resolve_roots(app: &AppHandle, scope: &str, base: &Option<String>, root: &str) -> Result<Vec<String>, String> {
    if scope == "store" {
        let home = app.path().home_dir().map_err(|error| error.to_string())?;
        let mount = match base.as_deref().map(str::trim) {
            Some(value) if !value.is_empty() => home.join(value.replace('\\', "/")),
            _ => home,
        };
        fs::create_dir_all(&mount).map_err(|error| format!("创建数据区目录失败: {error}"))?;
        return Ok(vec![mount.to_string_lossy().to_string()]);
    }
    if root.trim().is_empty() {
        return Err("工作空间未配置目录".into());
    }
    Ok(vec![root.to_string()])
}

fn success(execute_code: &str, data: Value) -> Value {
    json!({"status": 200, "executeCode": execute_code, "message": "ok", "data": data, "metadata": {}})
}

fn failure(message: &str) -> Value {
    json!({"status": 500, "executeCode": "500", "message": message, "data": Value::Null, "metadata": {}})
}
