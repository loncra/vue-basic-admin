use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::agent_fs_resolver::{ready, AgentFsFuture, AgentFsResolver};
use crate::agent_fs_support::{base64_decode, base64_encode, ok, optional_text, text, DispatchBody};

pub const JOURNAL_DIR: &str = ".agentscope-runtime";

const DATABASE_NAME: &str = "journal.sqlite3";

pub struct JournalValue {
    pub version: i64,
    pub bytes: Vec<u8>,
}

pub fn is_journal_segment(segment: &str) -> bool {
    segment.eq_ignore_ascii_case(JOURNAL_DIR)
}

pub fn is_journal_path(path: &Path, root: &str) -> bool {
    let root_path = PathBuf::from(root);
    let relative = path.strip_prefix(&root_path).unwrap_or(path);
    relative
        .components()
        .any(|component| is_journal_segment(&component.as_os_str().to_string_lossy()))
        || path
            .components()
            .any(|component| is_journal_segment(&component.as_os_str().to_string_lossy()))
}

pub fn read(root: &str, key: &str) -> Result<Option<JournalValue>, String> {
    let key = journal_key(key)?;
    let database = database_path(root);
    if !database.exists() {
        return Ok(None);
    }
    let connection = connect(root)?;
    connection
        .query_row(
            "SELECT version, payload FROM session_objects WHERE path = ?1",
            params![key],
            |row| {
                Ok(JournalValue {
                    version: row.get(0)?,
                    bytes: row.get(1)?,
                })
            },
        )
        .optional()
        .map_err(|error| format!("Journal read failed: {error}"))
}

pub fn read_all(root: &str, keys: &[String]) -> Result<Vec<(String, JournalValue)>, String> {
    let mut values = Vec::new();
    let database = database_path(root);
    if keys.is_empty() || !database.exists() {
        return Ok(values);
    }
    let connection = connect(root)?;
    let mut statement = connection
        .prepare("SELECT version, payload FROM session_objects WHERE path = ?1")
        .map_err(|error| format!("Journal batch read failed: {error}"))?;
    for key in keys {
        let key = journal_key(key)?;
        let value = statement
            .query_row(params![key], |row| {
                Ok(JournalValue {
                    version: row.get(0)?,
                    bytes: row.get(1)?,
                })
            })
            .optional()
            .map_err(|error| format!("Journal batch read failed: {error}"))?;
        if let Some(value) = value {
            values.push((key, value));
        }
    }
    Ok(values)
}

pub fn list(root: &str, prefix: &str) -> Result<Vec<String>, String> {
    let database = database_path(root);
    if !database.exists() {
        return Ok(Vec::new());
    }
    let connection = connect(root)?;
    let mut statement = connection
        .prepare("SELECT path FROM session_objects WHERE substr(path, 1, length(?1)) = ?1 ORDER BY path")
        .map_err(|error| format!("Journal discovery failed: {error}"))?;
    let rows = statement
        .query_map(params![prefix], |row| row.get::<_, String>(0))
        .map_err(|error| format!("Journal discovery failed: {error}"))?;
    let mut paths = Vec::new();
    for row in rows {
        paths.push(row.map_err(|error| format!("Journal discovery failed: {error}"))?);
    }
    Ok(paths)
}

pub fn compare_and_set(root: &str, key: &str, expected: i64, bytes: &[u8]) -> Result<bool, String> {
    if expected < 0 || expected == i64::MAX {
        return Err("Invalid journal object version".into());
    }
    let key = journal_key(key)?;
    let connection = connect(root)?;
    let updated = if expected == 0 {
        connection
            .execute(
                "INSERT INTO session_objects(path, version, payload) VALUES (?1, 1, ?2) ON CONFLICT(path) DO NOTHING",
                params![key, bytes],
            )
            .map_err(|error| format!("Journal CAS failed: {error}"))?
    } else {
        connection
            .execute(
                "UPDATE session_objects SET version = version + 1, payload = ?1 WHERE path = ?2 AND version = ?3",
                params![bytes, key, expected],
            )
            .map_err(|error| format!("Journal CAS failed: {error}"))?
    };
    Ok(updated == 1)
}

pub fn value_json(value: &JournalValue, encode: fn(&[u8]) -> String) -> Value {
    json!({
        "version": value.version,
        "contentBase64": encode(&value.bytes)
    })
}

fn journal_key(raw: &str) -> Result<String, String> {
    let key = raw.replace('\\', "/");
    if key.split('/').any(|segment| segment == ".." || is_journal_segment(segment)) {
        return Err("Journal path traversal".into());
    }
    if Path::new(&key).is_absolute() || key.starts_with('/') {
        return Err("Journal path traversal".into());
    }
    Ok(key)
}

fn journal_root(root: &str) -> PathBuf {
    PathBuf::from(root).join(JOURNAL_DIR)
}

fn database_path(root: &str) -> PathBuf {
    journal_root(root).join(DATABASE_NAME)
}

fn connect(root: &str) -> Result<Connection, String> {
    let database = database_path(root);
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let candidate = PathBuf::from(format!("{}{}", database.to_string_lossy(), suffix));
        if is_symlink(&candidate) {
            return Err("Journal symlink paths are not supported".into());
        }
    }
    if let Some(parent) = database.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("Cannot create journal root: {error}"))?;
        if is_symlink(parent) {
            return Err("Journal symlink paths are not supported".into());
        }
    }
    let connection = Connection::open(&database).map_err(|error| format!("Cannot open journal: {error}"))?;
    connection
        .busy_timeout(Duration::from_millis(10_000))
        .map_err(|error| format!("Cannot open journal: {error}"))?;
    connection
        .pragma_update(None, "journal_mode", "DELETE")
        .map_err(|error| format!("Cannot open journal: {error}"))?;
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(|error| format!("Cannot open journal: {error}"))?;
    connection
        .execute_batch(
            "PRAGMA synchronous=EXTRA;
             CREATE TABLE IF NOT EXISTS session_objects (
                 path TEXT PRIMARY KEY,
                 version INTEGER NOT NULL CHECK(version > 0),
                 payload BLOB NOT NULL
             );",
        )
        .map_err(|error| format!("Cannot open journal: {error}"))?;
    Ok(connection)
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

pub struct JournalReadResolver;
pub struct JournalReadAllResolver;
pub struct JournalListResolver;
pub struct JournalCasResolver;

impl AgentFsResolver for JournalReadResolver {
    fn operation(&self) -> &'static str { "journalRead" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(journal_read(params, root))
    }
}

impl AgentFsResolver for JournalReadAllResolver {
    fn operation(&self) -> &'static str { "journalReadAll" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(journal_read_all(params, root))
    }
}

impl AgentFsResolver for JournalListResolver {
    fn operation(&self) -> &'static str { "journalList" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(journal_list(params, root))
    }
}

impl AgentFsResolver for JournalCasResolver {
    fn operation(&self) -> &'static str { "journalCas" }
    fn resolve<'a>(&'a self, params: &'a Value, root: &'a str, _prefix: &'a str) -> AgentFsFuture<'a> {
        ready(journal_cas(params, root))
    }
}

fn journal_read(params: &Value, root: &str) -> Result<DispatchBody, String> {
    match read(root, &text(params, "key")?)? {
        Some(value) => ok(value_json(&value, base64_encode)),
        None => ok(json!({})),
    }
}

fn journal_read_all(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let keys = params
        .get("keys")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|item| item.as_str().unwrap_or("").to_string())
        .collect::<Vec<_>>();
    let mut values = serde_json::Map::new();
    for (key, value) in read_all(root, &keys)? {
        values.insert(key, value_json(&value, base64_encode));
    }
    ok(json!({"values": values}))
}

fn journal_list(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let prefix = optional_text(params, "prefix").unwrap_or_default();
    ok(json!({"paths": list(root, &prefix)?}))
}

fn journal_cas(params: &Value, root: &str) -> Result<DispatchBody, String> {
    let key = text(params, "key")?;
    let expected = params
        .get("expectedVersion")
        .and_then(Value::as_i64)
        .ok_or_else(|| "缺少 expectedVersion".to_string())?;
    let bytes = base64_decode(params.get("contentBase64").and_then(Value::as_str).unwrap_or(""))?;
    ok(json!({"updated": compare_and_set(root, &key, expected, &bytes)?}))
}
