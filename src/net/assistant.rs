//! Falcon assistant (Gemini, user's own key entered inside the app).
//! Answers about the current title without spoilers.

use super::{agent_status, enc};
use serde_json::{json, Value};

pub fn ask(key: &str, title: &str, overview: &str, question: &str) -> Result<String, String> {
    let prompt = format!(
        "أنت مساعد Falcon. أجب بالعربية الفصحى باختصار ودون حرق للأحداث عن العمل «{title}». نبذته: {overview}\nالسؤال: {question}"
    );
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash:generateContent?key={}",
        enc(key)
    );
    let mut r = agent_status()
        .post(url)
        .header("Content-Type", "application/json")
        .send_json(json!({"contents": [{"parts": [{"text": prompt}]}]}))
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if !(200..300).contains(&status) {
        return Err(super::error_message(&v, "تعذّر رد المساعد"));
    }
    let text = v["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if text.is_empty() {
        Err("رد فارغ من المساعد".to_string())
    } else {
        Ok(text)
    }
}
