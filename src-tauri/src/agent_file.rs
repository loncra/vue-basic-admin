use std::fs;
use std::io::{BufRead, BufReader};

use serde_json::{json, Value};

use crate::agent_fs_resolver::{ready, AgentFsFuture, AgentFsResolver};
use crate::agent_fs_support::{
    base64_decode, base64_encode, default_path, display_path, file_entry, matches_glob, ok, optional_text,
    resolve_path, text, visit, DispatchBody, MAX_FILE_BYTES,
};
use crate::agent_journal;

pub struct LsResolver;
pub struct ReadResolver;
pub struct WriteResolver;
pub struct EditResolver;
pub struct GrepResolver;
pub struct GlobResolver;
pub struct UploadResolver;
pub struct DownloadResolver;
pub struct DeleteResolver;
pub struct MoveResolver;
pub struct ExistsResolver;

impl AgentFsResolver for LsResolver {
    fn operation(&self) -> &'static str { "ls" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(ls(params, root, prefix))
    }
}

impl AgentFsResolver for ReadResolver {
    fn operation(&self) -> &'static str { "read" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(read(params, root))
    }
}

impl AgentFsResolver for WriteResolver {
    fn operation(&self) -> &'static str { "write" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(write(params, root, prefix))
    }
}

impl AgentFsResolver for EditResolver {
    fn operation(&self) -> &'static str { "edit" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(edit(params, root, prefix))
    }
}

impl AgentFsResolver for GrepResolver {
    fn operation(&self) -> &'static str { "grep" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(grep(params, root, prefix))
    }
}

impl AgentFsResolver for GlobResolver {
    fn operation(&self) -> &'static str { "glob" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(glob_files(params, root, prefix))
    }
}

impl AgentFsResolver for UploadResolver {
    fn operation(&self) -> &'static str { "upload" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(upload(params, root))
    }
}

impl AgentFsResolver for DownloadResolver {
    fn operation(&self) -> &'static str { "download" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(download(params, root))
    }
}

impl AgentFsResolver for DeleteResolver {
    fn operation(&self) -> &'static str { "delete" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(delete(params, root))
    }
}

impl AgentFsResolver for MoveResolver {
    fn operation(&self) -> &'static str { "move" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, prefix: &'a str) -> AgentFsFuture<'a> {
        ready(move_path(params, root, prefix))
    }
}

impl AgentFsResolver for ExistsResolver {
    fn operation(&self) -> &'static str { "exists" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(exists(params, root))
    }
}

fn ls(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let raw = optional_text(params, "path").unwrap_or_else(|| default_path(prefix));
    let path = resolve_path(&raw, root)?;
    if !path.is_dir() {
        return ok(json!({"entries": []}));
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(&path).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if agent_journal::is_journal_path(&entry.path(), root) {
            continue;
        }
        entries.push(file_entry(&entry.path(), &display_path(&entry.path(), root, prefix)));
    }
    ok(json!({"entries": entries}))
}

fn read(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let path = resolve_path(&text(params, "path")?, root)?;
    if !path.is_file() {
        return Err("不是普通文件".into());
    }
    let meta = fs::metadata(&path).map_err(|error| error.to_string())?;
    if meta.len() > MAX_FILE_BYTES {
        return Err("文件过大".into());
    }
    let content = fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let offset = params.get("offset").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
    let limit = params.get("limit").and_then(Value::as_i64).unwrap_or(0);
    let lines: Vec<&str> = content.split_inclusive('\n').collect();
    let end = if limit <= 0 { lines.len() } else { (offset + limit as usize).min(lines.len()) };
    let slice = if offset >= lines.len() { "" } else { &lines[offset..end].concat() };
    ok(json!({"content": slice, "encoding": "utf-8"}))
}

fn write(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let raw = text(params, "path")?;
    let path = resolve_path(&raw, root)?;
    let overwrite = params.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    if path.exists() && !overwrite {
        return Err("文件已存在".into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::write(&path, optional_text(params, "content").unwrap_or_default()).map_err(|error| error.to_string())?;
    ok(json!({"path": display_path(&path, root, prefix)}))
}

fn edit(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let raw = text(params, "path")?;
    let path = resolve_path(&raw, root)?;
    if !path.is_file() {
        return Err("不是普通文件".into());
    }
    let old = text(params, "oldString")?;
    let new = text(params, "newString")?;
    if old == new {
        return Err("替换内容没有变化".into());
    }
    let content = fs::read_to_string(&path).map_err(|error| error.to_string())?;
    let count = content.matches(&old).count();
    if count == 0 {
        return Err("找不到要替换的内容".into());
    }
    let replace_all = params.get("replaceAll").and_then(Value::as_bool).unwrap_or(false);
    if !replace_all && count != 1 {
        return Err("要替换的内容不唯一".into());
    }
    let updated = if replace_all { content.replace(&old, &new) } else { content.replacen(&old, &new, 1) };
    fs::write(&path, updated).map_err(|error| error.to_string())?;
    ok(json!({"path": display_path(&path, root, prefix), "occurrences": count}))
}

fn grep(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let pattern = text(params, "pattern")?;
    let raw = optional_text(params, "path").unwrap_or_else(|| default_path(prefix));
    let base = resolve_path(&raw, root)?;
    let glob = optional_text(params, "glob");
    if !base.exists() {
        return ok(json!({"matches": []}));
    }
    let mut matches = Vec::new();
    let mut walked = 0usize;
    visit(&base, &mut walked, &mut |path| {
        if !path.is_file() {
            return;
        }
        let relative = display_path(path, root, prefix);
        if let Some(filter) = &glob {
            let name = path.file_name().and_then(|item| item.to_str()).unwrap_or("");
            if !matches_glob(filter, name) && !matches_glob(filter, &relative) {
                return;
            }
        }
        let Ok(file) = fs::File::open(path) else { return };
        for (index, line) in BufReader::new(file).lines().enumerate() {
            let Ok(line) = line else { return };
            if line.contains(&pattern) {
                matches.push(json!({"path": relative, "line": index + 1, "text": line}));
                if matches.len() >= 200 {
                    return;
                }
            }
        }
    })?;
    ok(json!({"matches": matches}))
}

fn glob_files(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let pattern = text(params, "pattern")?;
    let raw = optional_text(params, "path").unwrap_or_else(|| default_path(prefix));
    let base = resolve_path(&raw, root)?;
    if !base.is_dir() {
        return ok(json!({"matches": []}));
    }
    let mut matches = Vec::new();
    let mut walked = 0usize;
    visit(&base, &mut walked, &mut |path| {
        let relative = path.strip_prefix(&base).map(|item| item.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        if matches_glob(&pattern, &relative) {
            matches.push(file_entry(path, &display_path(path, root, prefix)));
        }
    })?;
    ok(json!({"matches": matches}))
}

fn upload(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let files = params.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut results = Vec::new();
    for file in files {
        let path = file.get("path").and_then(Value::as_str).unwrap_or("");
        let content = file.get("contentBase64").and_then(Value::as_str).unwrap_or("");
        let target = match resolve_path(path, root) {
            Ok(target) => target,
            Err(error) => {
                results.push(json!({"path": path, "error": error}));
                continue;
            }
        };
        if let Some(parent) = target.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                results.push(json!({"path": path, "error": error.to_string()}));
                continue;
            }
        }
        match base64_decode(content).and_then(|bytes| fs::write(&target, bytes).map_err(|error| error.to_string())) {
            Ok(()) => results.push(json!({"path": path})),
            Err(error) => results.push(json!({"path": path, "error": error})),
        }
    }
    ok(json!(results))
}

fn download(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let paths = params.get("paths").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut results = Vec::new();
    for item in paths {
        let raw = item.as_str().unwrap_or("");
        let path = match resolve_path(raw, root) {
            Ok(path) => path,
            Err(error) => {
                results.push(json!({"path": raw, "error": error}));
                continue;
            }
        };
        if !path.is_file() {
            results.push(json!({"path": raw, "error": "不是普通文件"}));
            continue;
        }
        match fs::read(&path) {
            Ok(bytes) => results.push(json!({"path": raw, "contentBase64": base64_encode(&bytes)})),
            Err(error) => results.push(json!({"path": raw, "error": error.to_string()})),
        }
    }
    ok(json!(results))
}

fn delete(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let raw = text(params, "path")?;
    let path = resolve_path(&raw, root)?;
    if !path.exists() {
        return ok(json!({"path": raw}));
    }
    if path.is_dir() {
        fs::remove_dir_all(&path).map_err(|error| error.to_string())?;
    } else {
        fs::remove_file(&path).map_err(|error| error.to_string())?;
    }
    ok(json!({"path": raw}))
}

fn move_path(params: &Value, root: &str, prefix: &str) -> Result<DispatchBody, String> {
    let from = resolve_path(&text(params, "fromPath")?, root)?;
    let to_raw = text(params, "toPath")?;
    let to = resolve_path(&to_raw, root)?;
    if !from.exists() {
        return Err("源路径不存在".into());
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    fs::rename(&from, &to).map_err(|error| error.to_string())?;
    ok(json!({"path": display_path(&to, root, prefix)}))
}

fn exists(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let path = resolve_path(&text(params, "path")?, root)?;
    ok(json!({"exists": path.exists()}))
}
