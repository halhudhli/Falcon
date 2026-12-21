//! Versioned JSON cache on disk. Cached home/manifests render instantly
//! on a warm start, then refresh in the background. A version mismatch
//! deletes the file instead of crashing. Writes are atomic (tmp+rename).

use serde_json::{json, Value};
use std::path::PathBuf;

pub const PKG_DIR: &str = "/data/data/com.halhudhli.falcon/files";
const CACHE_VERSION: u64 = 1;

pub fn data_dir() -> PathBuf {
    let p = PathBuf::from(PKG_DIR);
    if std::fs::create_dir_all(&p).is_ok() {
        p
    } else {
        let p = std::env::temp_dir().join("falcon");
        let _ = std::fs::create_dir_all(&p);
        p
    }
}

fn cache_path(name: &str) -> PathBuf {
    data_dir().join(format!("cache-{name}.json"))
}

pub fn cache_write(name: &str, payload: &Value) {
    let doc = json!({ "v": CACHE_VERSION, "data": payload });
    let path = cache_path(name);
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn cache_read(name: &str) -> Option<Value> {
    let text = std::fs::read_to_string(cache_path(name)).ok()?;
    let doc: Value = serde_json::from_str(&text).ok()?;
    if doc["v"].as_u64() != Some(CACHE_VERSION) {
        let _ = std::fs::remove_file(cache_path(name));
        return None;
    }
    Some(doc["data"].clone())
}

/// Plain settings file (no secrets in clear: keys/session live only as
/// Keystore-encrypted blobs inside this document).
pub fn settings_read() -> Value {
    let path = data_dir().join("falcon.json");
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn settings_write(doc: &Value) -> bool {
    let path = data_dir().join("falcon.json");
    // Unique tmp per writer: concurrent persist() calls sharing
    // one tmp path could rename over each other and lose the
    // session blob.
    let uniq = format!(
        "json.tmp.{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp = path.with_extension(uniq);
    let ok = std::fs::write(&tmp, doc.to_string()).is_ok()
        && std::fs::rename(&tmp, &path).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&tmp);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_roundtrip_and_version_guard() {
        cache_write("test", &json!({"a": 1}));
        assert_eq!(cache_read("test").unwrap()["a"], 1);
        // corrupt version is dropped, not crashed on
        std::fs::write(cache_path("test"), "{\"v\":99,\"data\":{}}").unwrap();
        assert!(cache_read("test").is_none());
    }
}
