//! App state + persistence. Secrets (Nuvio session, API keys) exist on
//! disk only as Keystore-encrypted blobs; if encryption is unavailable
//! they are kept in memory for the session and never written in clear.

use crate::bridge;
use crate::alerts::Alert;
use crate::data::{Channel, CompanyRef, EntityPage, Episode, PersonRef, RawAlert, RowData, Source, Title, Upcoming};
use crate::net::addons::Addon;
use crate::net::nuvio::Session;
use crate::player_settings::PlayerSettings;
use crate::sched::Pools;
use crate::store;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub struct State {
    pub pools: Pools,
    pub session: Option<Session>,
    pub addons: Vec<Addon>,
    pub failed_addons: Vec<String>,
    /// Honest addon-read state line for settings (counts/profile).
    pub addons_note: String,
    /// Explicit account state reason (never silent «دون حساب»).
    pub account_note: String,
    pub profile_id: i64,
    /// Profile whose addon rows live on the Nuvio server
    /// (1 when the active profile uses_primary_addons).
    pub addons_profile_id: i64,
    pub rows: Vec<RowData>,
    pub titles: HashMap<String, Title>,
    pub current: Option<Title>,
    pub current_video: String,
    pub episodes: Vec<Episode>,
    pub sources: Vec<Source>,
    pub visible_sources: Vec<usize>,
    pub source_filter: i32,
    pub source_addon_filter: String,
    /// «صفحة المصادر» setting: on = play opens the sources page;
    /// off = first good source plays directly, page only if none.
    pub sources_page_enabled: bool,
    pub sources_note: String,
    pub related: Vec<Title>,
    pub channels: Vec<Channel>,
    pub matches: Vec<crate::net::sports::Match>,
    pub match_channels: Vec<Option<usize>>,
    pub sports_fetched_at: i64,
    /// Guards against overlapping sports fetches (auto-refresh).
    pub sports_fetching: bool,
    pub sports_attempt_at: i64,
    /// Last auto-refresh failed; last good scores stay on screen.
    pub sports_auto_error: bool,
    pub library: Vec<Title>,
    pub progress: HashMap<String, (f64, f64)>,
    pub visible_channels: Vec<usize>,
    pub watched: std::collections::HashSet<String>,
    pub profiles: Vec<String>,
    pub keys: HashMap<String, String>,
    pub legacy_vo: bool,
    /// Player settings (Mawj reference §12), persisted whole.
    pub player: PlayerSettings,
    /// Animated background setting. Off (the default since
    /// «انقضاضة الفجر») = the fixed dawn-dive artwork at full
    /// colour behind every page; on = the falcon loop video.
    pub animated_bg: bool,
    pub generation: u64,
    pub diag: Vec<String>,
    pub exit_text: String,
    pub upcoming: Vec<Upcoming>,
    pub upcoming_note: String,
    /// Episode alerts: master switch (persisted, default off so the
    /// notification permission is only asked on activation), per
    /// series mutes ("typ:id", persisted), last dated episodes and
    /// the computed schedule handed to AlarmManager.
    pub alerts_enabled: bool,
    pub alerts_muted: std::collections::HashSet<String>,
    pub alerts_raw: Vec<RawAlert>,
    pub alerts_plan: Vec<Alert>,
    pub simkl_line: String,
    pub mdblist_line: String,
    /// Write-back counters (Simkl/MDBList), shown in diagnostics.
    /// Session-only, honest zeros until a write actually lands.
    pub tracker_write_ok: u64,
    pub tracker_write_fail: u64,
    pub tracker_write_last: String,
    /// Dedup guards: last play-start / completion already mirrored.
    pub tracker_last_play: String,
    pub tracker_last_completion: String,
    /// Last title-extras summary (collection/facts/providers counts)
    /// and taste-board summary, for diagnostics.
    pub extras_line: String,
    pub taste_line: String,
    /// Library titles already attempted for TMDB taste enrichment,
    /// so a failure is not refetched on every library visit.
    pub taste_attempted: std::collections::HashSet<String>,
    pub current_people: Vec<PersonRef>,
    pub current_companies: Vec<CompanyRef>,
    pub entity: Option<EntityPage>,
    pub entity_generation: u64,
    pub yt_videos: Vec<crate::net::youtube::Video>,
    pub music: Vec<crate::net::music::Track>,
    pub yt_enabled: bool,
    /// Seasonal layer: mode 0 auto (by Riyadh date) / 1 off /
    /// 2 manual preview; manual season 1..6 (see season_name).
    pub season_mode: i32,
    pub season_manual: i32,
    pub back_stack: Vec<i32>,
}

impl State {
    pub fn new() -> State {
        State {
            pools: Pools::new(),
            session: None,
            addons: Vec::new(),
            failed_addons: Vec::new(),
            addons_note: String::new(),
            account_note: String::new(),
            profile_id: 1,
            addons_profile_id: 1,
            rows: Vec::new(),
            titles: HashMap::new(),
            current: None,
            current_video: String::new(),
            episodes: Vec::new(),
            sources: Vec::new(),
            visible_sources: Vec::new(),
            source_filter: 0,
            source_addon_filter: String::new(),
            sources_page_enabled: true,
            sources_note: String::new(),
            related: Vec::new(),
            channels: Vec::new(),
            matches: Vec::new(),
            match_channels: Vec::new(),
            sports_fetched_at: 0,
            sports_fetching: false,
            sports_attempt_at: 0,
            sports_auto_error: false,
            library: Vec::new(),
            progress: HashMap::new(),
            visible_channels: Vec::new(),
            watched: std::collections::HashSet::new(),
            profiles: Vec::new(),
            keys: HashMap::new(),
            legacy_vo: false,
            player: PlayerSettings::default(),
            animated_bg: false,
            generation: 0,
            diag: Vec::new(),
            exit_text: String::new(),
            upcoming: Vec::new(),
            upcoming_note: String::new(),
            alerts_enabled: false,
            alerts_muted: std::collections::HashSet::new(),
            alerts_raw: Vec::new(),
            alerts_plan: Vec::new(),
            simkl_line: String::new(),
            mdblist_line: String::new(),
            tracker_write_ok: 0,
            tracker_write_fail: 0,
            tracker_write_last: String::new(),
            tracker_last_play: String::new(),
            tracker_last_completion: String::new(),
            extras_line: String::new(),
            taste_line: String::new(),
            taste_attempted: std::collections::HashSet::new(),
            current_people: Vec::new(),
            current_companies: Vec::new(),
            entity: None,
            entity_generation: 0,
            yt_videos: Vec::new(),
            music: Vec::new(),
            yt_enabled: true,
            season_mode: 0,
            season_manual: 1,
            back_stack: Vec::new(),
        }
    }

    pub fn log(&mut self, line: impl Into<String>) {
        let line = line.into();
        crate::log_stage(&line);
        self.diag.push(line);
        if self.diag.len() > 200 {
            self.diag.drain(0..50);
        }
    }

    pub fn index_titles(&mut self) {
        for row in &self.rows {
            for t in &row.titles {
                self.titles
                    .entry(format!("{}:{}", t.typ, t.id))
                    .or_insert_with(|| t.clone());
            }
        }
    }

    /// Returns false when a session exists but could not be
    /// encrypted/stored, so callers can say so instead of silence.
    pub fn persist(&self) -> bool {
        let mut doc = store::settings_read();
        doc["legacy_vo"] = json!(self.player.legacy_vo());
        doc["player_settings"] = self.player.to_json();
        // v2 key: the dawn artwork became the default, so an old
        // animated_bg=true must not silently keep the video as
        // the default after upgrade. The video stays one switch
        // away and that choice then persists under v2.
        doc["animated_bg_v2"] = json!(self.animated_bg);
        doc["yt_enabled"] = json!(self.yt_enabled);
        doc["sources_page_enabled"] = json!(self.sources_page_enabled);
        doc["season_mode"] = json!(self.season_mode);
        doc["season_manual"] = json!(self.season_manual);
        doc["alerts_enabled"] = json!(self.alerts_enabled);
        let mut muted: Vec<&String> = self.alerts_muted.iter().collect();
        muted.sort();
        doc["alerts_muted"] = json!(muted);
        if let Some(s) = &self.session {
            let plain = json!({
                "access_token": s.access_token,
                "refresh_token": s.refresh_token,
                "user_id": s.user_id,
                "email": s.email,
                "expires_at": s.expires_at,
                "profile_id": s.profile_id,
                "profile_name": s.profile_name,
            })
            .to_string();
            match bridge::secure_encrypt(&plain) {
                Some(blob) => {
                    // Roundtrip proof: a blob that does not decrypt
                    // back to the same session is a failed save,
                    // announced, never silent «دون حساب» later.
                    if bridge::secure_decrypt(&blob).as_deref() != Some(plain.as_str()) {
                        crate::log_stage("session persist FAILED: roundtrip mismatch");
                        return false;
                    }
                    doc["session_enc"] = json!(blob)
                }
                None => {
                    crate::log_stage("session persist FAILED: secure_encrypt unavailable");
                    return false;
                }
            }
        } else {
            doc["session_enc"] = Value::Null;
        }
        if !self.keys.is_empty() {
            let plain = json!(self.keys).to_string();
            if let Some(blob) = bridge::secure_encrypt(&plain) {
                doc["keys_enc"] = json!(blob);
            }
        }
        if !store::settings_write(&doc) {
            crate::log_stage("session persist FAILED: settings write");
            return false;
        }
        // Verify the blob actually landed on disk.
        if self.session.is_some()
            && store::settings_read()["session_enc"].as_str().unwrap_or("").is_empty()
        {
            crate::log_stage("session persist FAILED: blob missing after write");
            return false;
        }
        true
    }

    pub fn load_persisted(&mut self) {
        let doc = store::settings_read();
        self.legacy_vo = doc["legacy_vo"].as_bool().unwrap_or(false);
        self.player = PlayerSettings::from_json(&doc["player_settings"]);
        // Migrate the old single legacy_vo switch into the renderer
        // choice when no player settings were saved yet.
        if doc["player_settings"].is_null() && self.legacy_vo {
            self.player.renderer = "gpu".to_string();
        }
        self.legacy_vo = self.player.legacy_vo();
        self.animated_bg = doc["animated_bg_v2"].as_bool().unwrap_or(false);
        self.sources_page_enabled = doc["sources_page_enabled"].as_bool().unwrap_or(true);
        self.yt_enabled = doc["yt_enabled"].as_bool().unwrap_or(true);
        self.season_mode = sanitize_season_mode(doc["season_mode"].as_i64().unwrap_or(0));
        self.season_manual = sanitize_season(doc["season_manual"].as_i64().unwrap_or(1));
        self.alerts_enabled = doc["alerts_enabled"].as_bool().unwrap_or(false);
        if let Some(list) = doc["alerts_muted"].as_array() {
            self.alerts_muted = list
                .iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect();
        }
        match doc["session_enc"].as_str() {
            Some(blob) if !blob.is_empty() => {
                match bridge::secure_decrypt(blob)
                    .and_then(|p| serde_json::from_str::<Value>(&p).ok())
                {
                    Some(v) => {
                        let sess = Session {
                            access_token: v["access_token"].as_str().unwrap_or("").to_string(),
                            refresh_token: v["refresh_token"].as_str().unwrap_or("").to_string(),
                            user_id: v["user_id"].as_str().unwrap_or("").to_string(),
                            email: v["email"].as_str().unwrap_or("").to_string(),
                            expires_at: v["expires_at"].as_i64().unwrap_or(0),
                            profile_id: v["profile_id"].as_i64().unwrap_or(0),
                            profile_name: v["profile_name"].as_str().unwrap_or("").to_string(),
                        };
                        if sess.access_token.is_empty() && sess.refresh_token.is_empty() {
                            self.account_note = "جلسة محفوظة فارغة — يُسجَّل الدخول من جديد".into();
                            crate::log_stage("session restore: empty tokens");
                        } else {
                            crate::log_stage("session restored from Keystore blob");
                            self.session = Some(sess);
                        }
                    }
                    None => {
                        self.account_note =
                            "تعذّرت استعادة الجلسة المحفوظة — يُسجَّل الدخول من جديد".into();
                        crate::log_stage("session restore FAILED: decrypt/parse");
                    }
                }
            }
            _ => {
                self.account_note = "لا جلسة محفوظة — يُسجَّل الدخول إلى Nuvio".into();
                crate::log_stage("session restore: no saved blob");
            }
        }
        if let Some(blob) = doc["keys_enc"].as_str() {
            if let Some(plain) = bridge::secure_decrypt(blob) {
                if let Ok(v) = serde_json::from_str::<Value>(&plain) {
                    if let Some(obj) = v.as_object() {
                        for (k, val) in obj {
                            if let Some(s) = val.as_str() {
                                self.keys.insert(k.clone(), s.to_string());
                            }
                        }
                    }
                }
            }
        }
    }
}

pub type Shared = Arc<Mutex<State>>;

pub fn shared() -> Shared {
    Arc::new(Mutex::new(State::new()))
}

pub fn lock(st: &Shared) -> std::sync::MutexGuard<'_, State> {
    st.lock().unwrap_or_else(|e| e.into_inner())
}

/// Serialize rows for the warm-start cache (no addon URLs, no secrets).
pub fn rows_to_json(rows: &[RowData]) -> Value {
    json!(rows
        .iter()
        .map(|r| {
            json!({
                "title": r.title,
                "titles": r.titles.iter().map(|t| json!({
                    "id": t.id, "typ": t.typ, "name": t.name, "original": t.original,
                    "poster": t.poster, "background": t.background,
                    "year": t.year, "rating": t.rating,
                    "overview": t.overview, "genres": t.genres,
                    "addon": t.addon, "progress": t.progress,
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>())
}

pub fn rows_from_json(v: &Value) -> Vec<RowData> {
    let mut rows = Vec::new();
    if let Some(list) = v.as_array() {
        for r in list {
            let mut titles = Vec::new();
            if let Some(ts) = r["titles"].as_array() {
                for t in ts {
                    titles.push(Title {
                        id: t["id"].as_str().unwrap_or("").to_string(),
                        typ: t["typ"].as_str().unwrap_or("movie").to_string(),
                        name: t["name"].as_str().unwrap_or("").to_string(),
                        original: t["original"].as_str().unwrap_or("").to_string(),
                        poster: t["poster"].as_str().unwrap_or("").to_string(),
                        background: t["background"].as_str().unwrap_or("").to_string(),
                        year: t["year"].as_str().unwrap_or("").to_string(),
                        rating: t["rating"].as_str().unwrap_or("").to_string(),
                        overview: t["overview"].as_str().unwrap_or("").to_string(),
                        genres: crate::net::str_list(&t["genres"]),
                        addon: t["addon"].as_str().unwrap_or("").to_string(),
                        progress: t["progress"].as_f64().unwrap_or(0.0) as f32,
                        ..Default::default()
                    });
                }
            }
            if !titles.is_empty() {
                rows.push(RowData {
                    title: r["title"].as_str().unwrap_or("").to_string(),
                    titles,
                });
            }
        }
    }
    rows
}

/// Seasonal layer over the chosen identity (never replaces it).
/// Season ids: 0 none, 1 winter, 2 spring, 3 summer, 4 autumn,
/// 5 Saudi National Day (23 September), 6 Saudi Founding Day
/// (22 February). Religious occasions are deliberately not given a
/// decorative automatic theme here; they are left to the general
/// season of their date rather than risk an unworthy treatment.
pub fn season_name(i: i32) -> &'static str {
    match i {
        1 => "الشتاء",
        2 => "الربيع",
        3 => "الصيف",
        4 => "الخريف",
        5 => "اليوم الوطني السعودي",
        6 => "يوم التأسيس السعودي",
        _ => "دون طبقة موسمية",
    }
}

pub fn sanitize_season_mode(v: i64) -> i32 {
    if (0..=2).contains(&v) { v as i32 } else { 0 }
}

pub fn sanitize_season(v: i64) -> i32 {
    if (1..=6).contains(&v) { v as i32 } else { 1 }
}

/// Automatic season for a Gregorian month/day. The two national
/// occasions get a dignified week around their day (20-26 September,
/// 19-25 February) and take priority over the general season.
pub fn season_for_month_day(month: i64, day: i64) -> i32 {
    if month == 9 && (20..=26).contains(&day) {
        return 5;
    }
    if month == 2 && (19..=25).contains(&day) {
        return 6;
    }
    match month {
        12 | 1 | 2 => 1,
        3 | 4 | 5 => 2,
        6 | 7 | 8 => 3,
        _ => 4,
    }
}

/// Automatic season for an epoch second, by the Riyadh date
/// (UTC+3, no DST) so the layer turns over at local midnight.
pub fn season_for_epoch(epoch: i64) -> i32 {
    let days = (epoch + 3 * 3600).div_euclid(86400);
    let (_, month, day) = crate::net::sports::civil_from_days(days);
    season_for_month_day(month, day)
}

/// The season actually applied for a mode/manual pair at an epoch:
/// off applies none, manual applies the chosen preview season,
/// auto applies the season of the Riyadh date.
pub fn applied_season(mode: i32, manual: i32, epoch: i64) -> i32 {
    match mode {
        1 => 0,
        2 => sanitize_season(manual as i64),
        _ => season_for_epoch(epoch),
    }
}

#[cfg(test)]
mod season_tests {
    use super::*;

    #[test]
    #[test]
    fn season_from_date_boundaries() {
        // General seasons by month.
        assert_eq!(season_for_month_day(12, 17), 1);
        assert_eq!(season_for_month_day(1, 15), 1);
        assert_eq!(season_for_month_day(3, 1), 2);
        assert_eq!(season_for_month_day(5, 31), 2);
        assert_eq!(season_for_month_day(6, 1), 3);
        assert_eq!(season_for_month_day(8, 31), 3);
        assert_eq!(season_for_month_day(9, 1), 4);
        assert_eq!(season_for_month_day(11, 30), 4);
        // National Day week (23 September) overrides autumn.
        assert_eq!(season_for_month_day(9, 19), 4);
        assert_eq!(season_for_month_day(9, 20), 5);
        assert_eq!(season_for_month_day(9, 23), 5);
        assert_eq!(season_for_month_day(9, 26), 5);
        assert_eq!(season_for_month_day(9, 27), 4);
        // Founding Day week (22 February) overrides winter.
        assert_eq!(season_for_month_day(2, 18), 1);
        assert_eq!(season_for_month_day(2, 19), 6);
        assert_eq!(season_for_month_day(2, 22), 6);
        assert_eq!(season_for_month_day(2, 25), 6);
        assert_eq!(season_for_month_day(2, 26), 1);
    }

    #[test]
    fn season_epoch_uses_riyadh_date_and_modes() {
        // 2026-09-22 22:00 UTC is already 23 September in Riyadh.
        let epoch = crate::net::sports::days_from_civil(2026, 9, 22) * 86400 + 22 * 3600;
        assert_eq!(season_for_epoch(epoch), 5);
        assert_eq!(applied_season(0, 1, epoch), 5);
        assert_eq!(applied_season(1, 5, epoch), 0);
        assert_eq!(applied_season(2, 3, epoch), 3);
        // Corrupt persisted values fall back safely.
        assert_eq!(sanitize_season_mode(9), 0);
        assert_eq!(sanitize_season_mode(-1), 0);
        assert_eq!(sanitize_season(0), 1);
        assert_eq!(sanitize_season(7), 1);
        for i in 0..=6 {
            assert!(!season_name(i).is_empty());
        }
    }
}
