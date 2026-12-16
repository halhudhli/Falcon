//! YouTube «Stream Tube» experience inside Falcon: search, trending and
//! ad-free internal playback with no key at all. Method adapted
//! functionally (no code copied) from Stream-Tube-Desktop (MIT, Avaneesh
//! Inamdar), credited in THIRD_PARTY.md: the Innertube visionOS client
//! returns an HLS manifest with no PO token and no JS challenge solving,
//! with the iOS client as fallback; the stream plays in libmpv, so no
//! ads are ever requested. SponsorBlock segments are fetched by hashed
//! video-id prefix and skipped automatically in the player. A YouTube
//! Data API key is optional, entered in-app only, and only upgrades
//! trending to the official most-popular chart; it is never required.
//!
//! Verified live 2026-12-16 before merging: visionOS HLS extraction OK,
//! iOS fallback OK, Innertube search returned real results, SponsorBlock
//! answered with real segments.

use super::enc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;

#[derive(Clone, Debug, Default)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub channel: String,
    pub meta: String, // duration · views · age, as YouTube phrases them
    pub thumb: String,
}

pub struct Stream {
    pub url: String,
    pub title: String,
    /// Caption track URLs, Arabic first (may be empty).
    pub subs: Vec<String>,
    /// SponsorBlock (start, end) seconds to skip automatically.
    pub skips: Vec<(f64, f64)>,
}

const VISION_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
    AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const IOS_UA: &str =
    "com.google.ios.youtube/20.10.4 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X; ar_SA)";
const WEB_UA: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

fn vision_client() -> Value {
    json!({"clientName": "VISIONOS", "clientVersion": "1.02",
        "deviceMake": "Apple", "deviceModel": "RealityDevice17,1",
        "osName": "visionOS", "osVersion": "25.0.12O432",
        "hl": "ar", "gl": "SA", "utcOffsetMinutes": 180})
}

fn ios_client() -> Value {
    json!({"clientName": "IOS", "clientVersion": "20.10.4",
        "deviceMake": "Apple", "deviceModel": "iPhone16,2",
        "osName": "iOS", "osVersion": "18.3.2.22D82",
        "hl": "ar", "gl": "SA", "utcOffsetMinutes": 180})
}

fn web_client() -> Value {
    json!({"clientName": "WEB", "clientVersion": "2.20251216.01.00",
        "hl": "ar", "gl": "SA", "utcOffsetMinutes": 180})
}

fn innertube(endpoint: &str, body: Value, ua: &str, name: &str, version: &str) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(25)))
        .http_status_as_error(false)
        .build()
        .into();
    let mut r = agent
        .post(format!("https://www.youtube.com/youtubei/v1/{endpoint}?prettyPrint=false"))
        .header("Content-Type", "application/json")
        .header("User-Agent", ua)
        .header("X-YouTube-Client-Name", name)
        .header("X-YouTube-Client-Version", version)
        .send_json(body)
        .map_err(|e| e.to_string())?;
    let status = r.status().as_u16();
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(super::error_message(&v, "تعذّر الطلب من يوتيوب"));
    }
    Ok(v)
}

fn text_of(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.to_string();
    }
    v["runs"]
        .as_array()
        .map(|runs| {
            runs.iter()
                .filter_map(|r| r["text"].as_str())
                .collect::<Vec<_>>()
                .join("")
        })
        .unwrap_or_default()
}

fn thumb_of(r: &Value, id: &str) -> String {
    r["thumbnail"]["thumbnails"]
        .as_array()
        .and_then(|t| t.last())
        .and_then(|t| t["url"].as_str())
        .map(|u| u.to_string())
        .unwrap_or_else(|| format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"))
}

/// Collect videoRenderer entries anywhere in an Innertube response.
pub fn parse_videos(v: &Value, out: &mut Vec<Video>) {
    match v {
        Value::Object(map) => {
            if let Some(r) = map.get("videoRenderer") {
                let id = r["videoId"].as_str().unwrap_or("").to_string();
                let title = text_of(&r["title"]);
                if !id.is_empty() && !title.is_empty() && !out.iter().any(|x| x.id == id) {
                    let channel = {
                        let c = text_of(&r["ownerText"]);
                        if c.is_empty() { text_of(&r["longBylineText"]) } else { c }
                    };
                    let meta = [
                        text_of(&r["lengthText"]),
                        text_of(&r["viewCountText"]),
                        text_of(&r["publishedTimeText"]),
                    ]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                    let thumb = thumb_of(r, &id);
                    out.push(Video { id, title, channel, meta, thumb });
                }
                return;
            }
            for child in map.values() {
                parse_videos(child, out);
            }
        }
        Value::Array(list) => {
            for child in list {
                parse_videos(child, out);
            }
        }
        _ => {}
    }
}

/// Search via Innertube (WEB client), no key. `params` restricts to videos.
pub fn search(query: &str) -> Result<Vec<Video>, String> {
    let v = innertube(
        "search",
        json!({"context": {"client": web_client()}, "query": query, "params": "EgIQAQ=="}),
        WEB_UA,
        "1",
        "2.20251216.01.00",
    )?;
    let mut out = Vec::new();
    parse_videos(&v, &mut out);
    out.truncate(30);
    Ok(out)
}

/// Trending. With the optional Data key: the official most-popular chart
/// for Saudi Arabia. Without it: Innertube results ordered by view count
/// (YouTube retired the trending feed itself in 2025, so the note in the
/// UI names the source honestly either way).
pub fn trending(data_key: &str) -> Result<(Vec<Video>, bool), String> {
    if !data_key.trim().is_empty() {
        let url = format!(
            "https://www.googleapis.com/youtube/v3/videos?part=snippet,contentDetails,statistics\
             &chart=mostPopular&regionCode=SA&maxResults=30&hl=ar&key={}",
            enc(data_key.trim())
        );
        let v = super::get_json(&url)?;
        let out = parse_data_videos(&v);
        if !out.is_empty() {
            return Ok((out, true));
        }
    }
    let v = innertube(
        "search",
        json!({"context": {"client": web_client()}, "query": "", "params": "CAMSAhAB"}),
        WEB_UA,
        "1",
        "2.20251216.01.00",
    )?;
    let mut out = Vec::new();
    parse_videos(&v, &mut out);
    out.truncate(30);
    Ok((out, false))
}

pub fn parse_data_videos(v: &Value) -> Vec<Video> {
    v["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|it| {
                    let id = it["id"].as_str()?.to_string();
                    let sn = &it["snippet"];
                    let views = it["statistics"]["viewCount"].as_str().unwrap_or("");
                    Some(Video {
                        title: sn["title"].as_str().unwrap_or("").to_string(),
                        channel: sn["channelTitle"].as_str().unwrap_or("").to_string(),
                        meta: if views.is_empty() {
                            String::new()
                        } else {
                            format!("{views} مشاهدة")
                        },
                        thumb: sn["thumbnails"]["high"]["url"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                        id,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Pick the playable URL from a player response: HLS manifest first
/// (visionOS/iOS), else the best muxed format carrying a plain URL.
pub fn stream_url(v: &Value) -> Option<String> {
    let sd = &v["streamingData"];
    if let Some(hls) = sd["hlsManifestUrl"].as_str() {
        if !hls.is_empty() {
            return Some(hls.to_string());
        }
    }
    sd["formats"]
        .as_array()?
        .iter()
        .filter_map(|f| {
            let url = f["url"].as_str()?;
            let height = f["height"].as_i64().unwrap_or(0);
            Some((height, url.to_string()))
        })
        .max_by_key(|(h, _)| *h)
        .map(|(_, u)| u)
}

/// Caption tracks from a player response, Arabic first, as WebVTT.
pub fn caption_urls(v: &Value) -> Vec<String> {
    let mut tracks: Vec<(bool, String)> = v["captions"]["playerCaptionsTracklistRenderer"]
        ["captionTracks"]
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|t| {
                    let base = t["baseUrl"].as_str()?;
                    let lang = t["languageCode"].as_str().unwrap_or("");
                    let sep = if base.contains('?') { "&" } else { "?" };
                    Some((lang.starts_with("ar"), format!("{base}{sep}fmt=vtt")))
                })
                .collect()
        })
        .unwrap_or_default();
    tracks.sort_by_key(|(ar, _)| if *ar { 0 } else { 1 });
    tracks.into_iter().take(6).map(|(_, u)| u).collect()
}

fn player(video_id: &str, client: Value, ua: &str, name: &str, version: &str) -> Result<Value, String> {
    innertube(
        "player",
        json!({"context": {"client": client}, "videoId": video_id,
            "playbackContext": {"contentPlaybackContext": {"html5Preference": "HTML5_PREF_WANTS"}},
            "contentCheckOk": true, "racyCheckOk": true}),
        ua,
        name,
        version,
    )
}

/// Resolve a video to an ad-free stream: visionOS HLS first, iOS fallback.
/// SponsorBlock is best-effort and never blocks playback.
pub fn resolve(video_id: &str) -> Result<Stream, String> {
    let mut last_reason = String::new();
    for (client, ua, name, version) in [
        (vision_client(), VISION_UA, "101", "1.02"),
        (ios_client(), IOS_UA, "5", "20.10.4"),
    ] {
        match player(video_id, client, ua, name, version) {
            Ok(v) => {
                if let Some(url) = stream_url(&v) {
                    return Ok(Stream {
                        url,
                        title: v["videoDetails"]["title"]
                            .as_str()
                            .unwrap_or("")
                            .to_string(),
                        subs: caption_urls(&v),
                        skips: sponsor_segments(video_id).unwrap_or_default(),
                    });
                }
                last_reason = v["playabilityStatus"]["reason"]
                    .as_str()
                    .unwrap_or("")
                    .to_string();
            }
            Err(e) => last_reason = e,
        }
    }
    Err(if last_reason.is_empty() {
        "تعذّر استخراج بث هذا المقطع — قد يكون مقيّدًا بالعمر أو المنطقة أو محذوفًا".to_string()
    } else {
        format!("تعذّر استخراج بث هذا المقطع: {last_reason}")
    })
}

/// First 4 hex chars of the SHA-256 of the video id (SponsorBlock's
/// privacy-preserving lookup; the full id never leaves the device).
pub fn hash_prefix(video_id: &str) -> String {
    let digest = Sha256::digest(video_id.as_bytes());
    digest[..2].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn parse_sponsor(v: &Value, video_id: &str) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    if let Some(list) = v.as_array() {
        for entry in list {
            if entry["videoID"].as_str() != Some(video_id) {
                continue;
            }
            if let Some(segs) = entry["segments"].as_array() {
                for s in segs {
                    if s["actionType"].as_str() != Some("skip") {
                        continue;
                    }
                    if let (Some(a), Some(b)) =
                        (s["segment"][0].as_f64(), s["segment"][1].as_f64())
                    {
                        if b > a {
                            out.push((a, b));
                        }
                    }
                }
            }
        }
    }
    out.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    out
}

pub fn sponsor_segments(video_id: &str) -> Result<Vec<(f64, f64)>, String> {
    let cats = enc("[\"sponsor\",\"selfpromo\",\"interaction\",\"intro\",\"outro\",\"preview\",\"music_offtopic\"]");
    let url = format!(
        "https://sponsor.ajay.app/api/skipSegments/{}?categories={cats}",
        hash_prefix(video_id)
    );
    // 404 simply means no segments for this prefix bucket.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .http_status_as_error(false)
        .user_agent(super::UA)
        .build()
        .into();
    let mut r = agent.get(&url).call().map_err(|e| e.to_string())?;
    if r.status().as_u16() != 200 {
        return Ok(Vec::new());
    }
    let v: Value = r.body_mut().read_json().map_err(|e| e.to_string())?;
    Ok(parse_sponsor(&v, video_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_renderers() {
        let v = json!({"contents": [{"videoRenderer": {
            "videoId": "abc123",
            "title": {"runs": [{"text": "عنوان "}, {"text": "المقطع"}]},
            "ownerText": {"runs": [{"text": "القناة"}]},
            "lengthText": {"simpleText": "3:21"},
            "viewCountText": {"simpleText": "١٠٠ مشاهدة"},
            "publishedTimeText": {"simpleText": "قبل يوم"},
            "thumbnail": {"thumbnails": [{"url": "https://i.ytimg.com/vi/abc123/hq.jpg"}]}
        }}]});
        let mut out = Vec::new();
        parse_videos(&v, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "عنوان المقطع");
        assert_eq!(out[0].channel, "القناة");
        assert!(out[0].meta.contains("3:21"));
    }

    #[test]
    fn hls_wins_over_formats() {
        let v = json!({"streamingData": {
            "hlsManifestUrl": "https://example/hls.m3u8",
            "formats": [{"url": "https://example/360.mp4", "height": 360}]
        }});
        assert_eq!(stream_url(&v).as_deref(), Some("https://example/hls.m3u8"));
        let v2 = json!({"streamingData": {"formats": [
            {"url": "https://example/360.mp4", "height": 360},
            {"url": "https://example/720.mp4", "height": 720}]}});
        assert_eq!(stream_url(&v2).as_deref(), Some("https://example/720.mp4"));
    }

    #[test]
    fn sponsor_hash_and_parse() {
        // sha256("dQw4w9WgXcQ") starts 5f6b… (verified live).
        assert_eq!(hash_prefix("dQw4w9WgXcQ"), "5f6b");
        let v = json!([
            {"videoID": "other", "segments": [{"actionType": "skip", "segment": [0.0, 5.0]}]},
            {"videoID": "dQw4w9WgXcQ", "segments": [
                {"actionType": "skip", "segment": [10.0, 20.5]},
                {"actionType": "mute", "segment": [30.0, 31.0]}]}
        ]);
        assert_eq!(parse_sponsor(&v, "dQw4w9WgXcQ"), vec![(10.0, 20.5)]);
    }

    #[test]
    fn arabic_captions_first() {
        let v = json!({"captions": {"playerCaptionsTracklistRenderer": {"captionTracks": [
            {"baseUrl": "https://example/en?x=1", "languageCode": "en"},
            {"baseUrl": "https://example/ar?x=1", "languageCode": "ar"}]}}});
        let urls = caption_urls(&v);
        assert!(urls[0].starts_with("https://example/ar"));
        assert!(urls[0].ends_with("fmt=vtt"));
    }
}
