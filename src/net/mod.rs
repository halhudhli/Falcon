pub mod addons;
pub mod assistant;
pub mod iptv;
pub mod music;
pub mod nuvio;
pub mod servers;
pub mod sports;
pub mod tmdb;
pub mod trackers;
pub mod upcoming;
pub mod youtube;

use serde_json::Value;
use std::io::Read;
use std::time::Duration;

pub const UA: &str = "Falcon/2.0 (Android tablet; Rust)";

pub fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent(UA)
        .build()
        .into()
}

/// Agent that returns error responses instead of Err, so callers can read
/// the provider's error body and status themselves.
pub fn agent_status() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .user_agent(UA)
        .http_status_as_error(false)
        .build()
        .into()
}

pub fn get_json(url: &str) -> Result<Value, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().read_json().map_err(|e| e.to_string())
}

pub fn get_text(url: &str) -> Result<String, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    r.body_mut().read_to_string().map_err(|e| e.to_string())
}

pub fn get_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut r = agent().get(url).call().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    r.body_mut()
        .as_reader()
        .take(8 * 1024 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

pub fn error_message(v: &Value, fallback: &str) -> String {
    v["error"]["message"]
        .as_str()
        .or_else(|| v["error_description"].as_str())
        .or_else(|| v["msg"].as_str())
        .or_else(|| v["message"].as_str())
        .or_else(|| v["error"].as_str())
        .unwrap_or(fallback)
        .to_string()
}

/// Percent-encode a path segment, keeping ':' (episode ids tt123:1:2).
pub fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b':' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn str_list(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enc_keeps_episode_colons() {
        assert_eq!(enc("tt123:1:2"), "tt123:1:2");
        assert_eq!(enc("a b/ج"), "a%20b%2F%D8%AC");
    }
}
