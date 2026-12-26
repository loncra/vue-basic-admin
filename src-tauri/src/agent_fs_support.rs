use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::Serialize;
use serde_json::Value;

use crate::agent_journal;

pub const WORKSPACE_ROOT: &str = "/workspace";
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_WALK: usize = 5_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    path: String,
    is_directory: bool,
    size: u64,
    modified_at: String,
}

pub struct DispatchBody {
    pub execute_code: String,
    pub data: Value,
}

pub fn ok(data: Value) -> Result<DispatchBody, String> {
    Ok(DispatchBody { execute_code: "200".to_string(), data })
}

pub fn text(params: &Value, key: &str) -> Result<String, String> {
    params.get(key).and_then(Value::as_str).map(str::to_string).ok_or_else(|| format!("缺少 {key}"))
}

pub fn optional_text(params: &Value, key: &str) -> Option<String> {
    params.get(key).and_then(Value::as_str).filter(|value| !value.is_empty()).map(str::to_string)
}

pub fn default_path(prefix: &str) -> String {
    if prefix == "/" { String::new() } else { WORKSPACE_ROOT.to_string() }
}

pub fn resolve_path(raw: &str, root: &str) -> Result<PathBuf, String> {
    if raw.split(['/', '\\']).any(|segment| segment == "..") {
        return Err("不允许路径穿越".into());
    }
    let mapped = map_virtual_root(raw, root);
    let path = PathBuf::from(&mapped);
    let path = if path.is_absolute() { path } else { PathBuf::from(root).join(path) };
    under_root(&path, root)?;
    if agent_journal::is_journal_path(&path, root) {
        return Err("Session journal is reserved for the runtime".into());
    }
    Ok(path)
}

pub fn under_root(path: &Path, root: &str) -> Result<(), String> {
    let root_path = PathBuf::from(root);
    let root_base = canonicalize_existing(&root_path).unwrap_or(root_path);
    let mut cursor = path.to_path_buf();
    let target = loop {
        if cursor.exists() {
            break canonicalize_existing(&cursor).unwrap_or(cursor);
        }
        match cursor.parent() {
            Some(parent) if parent != cursor => cursor = parent.to_path_buf(),
            _ => break path.to_path_buf(),
        }
    };
    if target.starts_with(&root_base) {
        Ok(())
    } else {
        Err("路径超出工作区".into())
    }
}

fn canonicalize_existing(path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

pub fn command_under_root(command: &str, root: &str) -> Result<(), String> {
    let bytes = command.as_bytes();
    let mut index = 0;
    while index + 2 < bytes.len() {
        let absolute = bytes[index].is_ascii_alphabetic()
            && bytes[index + 1] == b':'
            && (bytes[index + 2] == b'\\' || bytes[index + 2] == b'/');
        if !absolute {
            index += 1;
            continue;
        }
        let start = index;
        index += 3;
        while index < bytes.len() && !matches!(bytes[index], b'"' | b'\'' | b' ' | b';' | b'|' | b'&' | b'\n' | b'\r' | b')') {
            index += 1;
        }
        under_root(Path::new(&command[start..index]), root)?;
    }
    Ok(())
}

pub fn map_virtual_root(command: &str, root: &str) -> String {
    let host = root.replace('\\', "/").trim_end_matches('/').to_string();
    // Java 侧 CompositeFilesystem 列根目录时给 defaultBackend 传的是裸 "/"，
    // Windows 上 PathBuf::from("/") 会被当成绝对路径跑到盘符根，被 under_root 拒绝。
    // 这里把裸 "/" 直接映射成工作空间根。
    if command == "/" {
        return host;
    }
    let mut mapped = String::new();
    let mut cursor = 0;
    while let Some(offset) = command[cursor..].find(WORKSPACE_ROOT) {
        let at = cursor + offset;
        mapped.push_str(&command[cursor..at]);
        let next = at + WORKSPACE_ROOT.len();
        let boundary = next >= command.len() || matches!(command.as_bytes()[next], b'/' | b'\'' | b'"');
        if boundary { mapped.push_str(&host); } else { mapped.push_str(WORKSPACE_ROOT); }
        cursor = next;
    }
    mapped.push_str(&command[cursor..]);
    mapped
}

pub fn file_entry(path: &Path, display: &str) -> FileEntry {
    let meta = fs::metadata(path).ok();
    FileEntry {
        path: display.replace('\\', "/"),
        is_directory: meta.as_ref().map(|item| item.is_dir()).unwrap_or(false),
        size: meta.as_ref().map(|item| item.len()).unwrap_or(0),
        modified_at: meta.and_then(|item| item.modified().ok()).and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|duration| duration.as_secs().to_string()).unwrap_or_default(),
    }
}

pub fn display_path(path: &Path, root: &str, prefix: &str) -> String {
    let p = prefix.trim_end_matches('/');
    path.strip_prefix(PathBuf::from(root))
        .map(|relative| format!("{p}/{}", relative.to_string_lossy().replace('\\', "/")))
        .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"))
}

pub fn visit(path: &Path, walked: &mut usize, visitor: &mut dyn FnMut(&Path)) -> Result<(), String> {
    if *walked >= MAX_WALK {
        return Ok(());
    }
    *walked += 1;
    if path.is_file() {
        visitor(path);
        return Ok(());
    }
    if !path.is_dir() {
        return Ok(());
    }
    if path.file_name().and_then(|name| name.to_str()).is_some_and(agent_journal::is_journal_segment) {
        return Ok(());
    }
    for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
        visit(&entry.map_err(|error| error.to_string())?.path(), walked, visitor)?;
    }
    Ok(())
}

pub fn matches_glob(pattern: &str, text: &str) -> bool {
    let pattern = pattern.trim_start_matches('/');
    let text = text.trim_start_matches('/');
    if let Some(rest) = pattern.strip_prefix("**/") {
        return text.split('/').any(|segment| matches_glob(rest, segment)) || match_star(rest, text);
    }
    match_star(pattern, text) || text.rsplit('/').next().is_some_and(|name| match_star(pattern, name))
}

fn match_star(pattern: &str, text: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == text;
    }
    if !text.starts_with(parts[0]) {
        return false;
    }
    let mut cursor = parts[0].len();
    for (index, part) in parts.iter().enumerate().skip(1) {
        if index == parts.len() - 1 {
            return text[cursor..].ends_with(part);
        }
        if part.is_empty() {
            continue;
        }
        let Some(found) = text[cursor..].find(part) else { return false };
        cursor += found + part.len();
    }
    true
}

pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    let mut index = 0;
    while index + 3 <= bytes.len() {
        let value = ((bytes[index] as u32) << 16) | ((bytes[index + 1] as u32) << 8) | bytes[index + 2] as u32;
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        out.push(TABLE[((value >> 6) & 63) as usize] as char);
        out.push(TABLE[(value & 63) as usize] as char);
        index += 3;
    }
    if index < bytes.len() {
        let remain = bytes.len() - index;
        let mut value = (bytes[index] as u32) << 16;
        if remain == 2 { value |= (bytes[index + 1] as u32) << 8; }
        out.push(TABLE[((value >> 18) & 63) as usize] as char);
        out.push(TABLE[((value >> 12) & 63) as usize] as char);
        if remain == 2 {
            out.push(TABLE[((value >> 6) & 63) as usize] as char);
            out.push('=');
        } else {
            out.push('=');
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    fn value(byte: u8) -> Result<u8, String> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err("内容不是 base64".into()),
        }
    }
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'=' { break; }
        let first = value(bytes[index])?;
        let second = value(*bytes.get(index + 1).ok_or("内容不是 base64")?)?;
        let third = bytes.get(index + 2).copied().unwrap_or(b'=');
        let fourth = bytes.get(index + 3).copied().unwrap_or(b'=');
        out.push((first << 2) | (second >> 4));
        if third != b'=' {
            let third = value(third)?;
            out.push((second << 4) | (third >> 2));
            if fourth != b'=' { out.push((third << 6) | value(fourth)?); }
        }
        index += 4;
    }
    Ok(out)
}
