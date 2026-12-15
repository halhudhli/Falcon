mod data;
mod net;

/// Shim for std::__ndk1::__hash_memory: a bundled C++ dependency references
/// it, but NDK r28 libc++ does not export it, so dlopen failed before
/// android_main (the original no-launch root cause). FNV-1a is a correct
/// hash for unordered containers; exact libc++ values are not observable.
#[cfg(target_os = "android")]
#[export_name = "_ZNSt6__ndk113__hash_memoryEPKvm"]
pub extern "C" fn falcon_hash_memory(ptr: *const u8, len: usize) -> usize {
    let mut h: usize = 0xcbf29ce484222325usize;
    if !ptr.is_null() {
        for i in 0..len {
            h ^= unsafe { *ptr.add(i) } as usize;
            h = h.wrapping_mul(0x100000001b3usize);
        }
    }
    h
}

use data::{Channel, Download, Match, Source, Title, Track};
use serde_json::{json, Value};
use slint::{Color, Image, ModelRc, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

slint::include_modules!();

const PKG_DIR: &str = "/data/data/com.halhudhli.falcon/files";

/// Startup diagnostics: every stage is logged to logcat (tag "Falcon") so a
/// launch failure is never silent. Filter with: adb logcat -s Falcon
fn log_stage(msg: &str) {
    #[cfg(target_os = "android")]
    unsafe {
        extern "C" {
            fn __android_log_print(prio: i32, tag: *const u8, fmt: *const u8, ...) -> i32;
        }
        let tag = b"Falcon\0";
        let fmt = b"%s\0";
        if let Ok(c) = std::ffi::CString::new(msg) {
            __android_log_print(4, tag.as_ptr(), fmt.as_ptr(), c.as_ptr());
        }
    }
    eprintln!("Falcon: {msg}");
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let msg = format!("PANIC: {info}");
        log_stage(&msg);
        let _ = std::fs::write(
            std::path::PathBuf::from(PKG_DIR).join("falcon-crash.txt"),
            &msg,
        );
    }));
}

static SKIP_FONTS: AtomicBool = AtomicBool::new(false);

fn register_arabic_fonts() {
    if SKIP_FONTS.load(Ordering::SeqCst) {
        log_stage("fonts skipped on retry");
        return;
    }
    let r = std::panic::catch_unwind(|| {
        use slint::fontique_012::fontique;
        let mut collection = slint::fontique_012::shared_collection();
        for bytes in [
            // Diwan pair: Amiri display + IBM Plex Sans Arabic body (OFL).
            include_bytes!("../assets/fonts/Amiri-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/Amiri-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/IBMPlexSansArabic-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/IBMPlexSansArabic-Bold.ttf").as_slice(),
            // Stoop: Noto Kufi Arabic + Tajawal; Burqa: El Messiri + Almarai;
            // Inverted sky: Readex Pro + Rubik; Taut strings: Cairo + Almarai (OFL).
            include_bytes!("../assets/fonts/NotoKufiArabic.ttf").as_slice(),
            include_bytes!("../assets/fonts/Tajawal-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/Tajawal-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/ElMessiri.ttf").as_slice(),
            include_bytes!("../assets/fonts/Almarai-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/Almarai-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/ReadexPro.ttf").as_slice(),
            include_bytes!("../assets/fonts/Rubik.ttf").as_slice(),
            include_bytes!("../assets/fonts/Cairo.ttf").as_slice(),
        ] {
            let blob = fontique::Blob::new(std::sync::Arc::new(bytes.to_vec()));
            let _ = collection.register_fonts(blob, None);
        }
    });
    match r {
        Ok(()) => log_stage("arabic fonts registered"),
        Err(_) => log_stage("font registration panicked; continuing with system fonts"),
    }
}

fn data_dir() -> std::path::PathBuf {
    let p = std::path::PathBuf::from(PKG_DIR);
    if std::fs::create_dir_all(&p).is_ok() {
        p
    } else {
        let p = std::env::temp_dir().join("falcon");
        let _ = std::fs::create_dir_all(&p);
        p
    }
}

#[derive(Default)]
struct State {
    catalogue: Vec<Title>,
    catalogue_source: String,
    home_rows_data: Vec<(String, Vec<i32>)>,
    addon_infos: Vec<net::AddonInfo>,
    subtitles: Vec<(String, String, String)>,
    channels: Vec<Channel>,
    country: String,
    sport: String,
    matches: Vec<Match>,
    tracks: Vec<Track>,
    sources: Vec<Source>,
    files: Vec<(String, String, u64)>, // name, path, size
    yt: Vec<(String, String, String)>,
    ost: Vec<net::OstRow>,
    downloads: Vec<Download>,
    dl_flags: HashMap<usize, Arc<AtomicBool>>,
    library: HashSet<i32>,
    history: Vec<i32>,
    toggles: HashMap<String, bool>,
    keys: HashMap<String, String>,
    pins: HashMap<String, String>,
    profile: String,
    pin_buffer: String,
    pin_profile: usize,
    nuvio: Option<net::NuvioSession>,
    addons: Vec<String>,
    selected: i32,
    hero: i32,
    episode: u32,
    season: u32,
    player_url: String,
    player_segments: String,
    player_headers: String,
    player_subs: String,
    player_start: f64,
    current_video_id: String,
    gen_sources: u64,
    gen_search: u64,
    gen_channels: u64,
    sport_at: Option<Instant>,
    player_title: String,
    player_audio: bool,
    player_playing: bool,
    player_pos: f32,
    music_title: String,
    music_url: String,
    music_playing: bool,
    poster_bytes: HashMap<String, Vec<u8>>,
    diag: String,
    /// Why keys/session could not be stored encrypted, if that happened.
    /// Non-empty means nothing secret was written in clear text.
    secure_note: String,
    /// A keys_enc blob exists on disk but could not be decrypted at
    /// restore; persist must carry it over untouched instead of wiping it.
    secure_blob_kept: bool,
    last_exit: String,
    last_exit_abnormal: bool,
    identity: i32,
    counters: HashMap<String, u64>,
    started: Option<Instant>,
}

type Shared = Arc<Mutex<State>>;

fn bump(st: &Shared, key: &str) {
    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
    *s.counters.entry(key.to_string()).or_insert(0) += 1;
}

/// Serializes falcon.json writes so concurrent persists cannot interleave
/// the tmp file or resurrect a stale keys_enc blob.
static PERSIST_LOCK: Mutex<()> = Mutex::new(());

/// The only secret-bearing payload: in-app keys (TMDB/Gemini/Simkl/
/// MDBList/YouTube/EPG/Simkl token) plus the Nuvio session. It is stored
/// solely as the AES/GCM keys_enc blob (Android Keystore, SecureStore);
/// falcon.json never carries a key or session token in clear text.
fn secret_payload(s: &State) -> String {
    let keys: serde_json::Map<String, Value> = s.keys.iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    json!({
        "keys": keys,
        "nuvio": s.nuvio.as_ref().map(|n| json!({
            "backend": n.backend, "key": n.publishable_key,
            "access": n.access_token, "refresh": n.refresh_token,
            "user": n.user_id, "email": n.email,
        })),
    }).to_string()
}

/// Previous keys_enc blob from disk, to carry over when encryption fails
/// or an undecryptable blob must not be wiped by an unrelated persist.
fn previous_keys_enc() -> Option<Value> {
    let text = std::fs::read_to_string(data_dir().join("falcon.json")).ok()?;
    let old: Value = serde_json::from_str(&text).ok()?;
    old.get("keys_enc").filter(|b| b.is_string()).cloned()
}

/// Returns false when secrets exist but could not be encrypted; in that
/// case they are kept in memory only (plus any previous blob untouched),
/// never written in clear text, and secure_note says so.
fn persist(st: &Shared) -> bool {
    let _guard = PERSIST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (mut v, payload, has_secrets, blob_kept) = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        let v = json!({
            "toggles": s.toggles,
            "pins": s.pins,
            "library": s.library.iter().collect::<Vec<_>>(),
            "history": s.history,
            "profile": s.profile,
            "identity": s.identity,
            "addons": s.addons,
            "downloads": s.downloads.iter().map(|d| json!({
                "name": d.name, "url": d.url, "path": d.path,
                "done": d.done, "total": d.total, "finished": d.finished,
                "headers": d.headers,
            })).collect::<Vec<_>>(),
        });
        let has_secrets = s.keys.values().any(|k| !k.trim().is_empty())
            || s.nuvio.is_some();
        (v, secret_payload(&s), has_secrets, s.secure_blob_kept)
    };
    let mut secure_ok = true;
    if has_secrets {
        match platform::secure_encrypt(&payload) {
            Some(blob) => {
                v["keys_enc"] = Value::String(blob);
                let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                s.secure_note.clear();
                s.secure_blob_kept = false;
            }
            None => {
                secure_ok = false;
                let preserved = previous_keys_enc();
                if let Some(old) = &preserved {
                    v["keys_enc"] = old.clone();
                }
                st.lock().unwrap_or_else(|e| e.into_inner()).secure_note = if preserved.is_some() {
                    "تعذّر تشفير المفاتيح بـAndroid Keystore — لم تُحفظ التغييرات الجديدة ولم يُكتب شيء نصًا صريحًا؛ تبقى النسخة المشفرة السابقة كما هي".into()
                } else {
                    "تعذّر تشفير المفاتيح بـAndroid Keystore — لم تُحفظ المفاتيح ولا جلسة Nuvio نصًا صريحًا؛ تبقى في الذاكرة لهذه الجلسة فقط".into()
                };
            }
        }
    } else if blob_kept {
        // Nothing new to store, but an undecryptable blob is on disk:
        // carry it over so a transient Keystore failure cannot erase it.
        if let Some(old) = previous_keys_enc() {
            v["keys_enc"] = old;
        }
    } else {
        st.lock().unwrap_or_else(|e| e.into_inner()).secure_note.clear();
    }
    // Atomic write: tmp file + rename, never a torn falcon.json.
    let dir = data_dir();
    let tmp = dir.join("falcon.json.tmp");
    if std::fs::write(&tmp, v.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join("falcon.json"));
    }
    secure_ok
}

fn restore(st: &Shared) {
    let Ok(text) = std::fs::read_to_string(data_dir().join("falcon.json")) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    // Secrets come from the encrypted blob. A legacy file with clear-text
    // "keys"/"nuvio" is read once, then immediately re-saved encrypted
    // (persist strips the clear text even if encryption then fails).
    let legacy_plain = v["keys"].is_object() || v["nuvio"].is_object();
    let mut secret: Option<Value> = None;
    let mut secure_note = String::new();
    let mut blob_kept = false;
    if let Some(blob) = v["keys_enc"].as_str() {
        match platform::secure_decrypt(blob)
            .and_then(|plain| serde_json::from_str::<Value>(&plain).ok()) {
            Some(inner) => secret = Some(inner),
            None => {
                blob_kept = true;
                secure_note = "تعذّر فك تشفير المفاتيح المحفوظة بـAndroid Keystore — لم تُقرأ أي مفاتيح صريحة؛ تُعاد كتابة المفاتيح في الإعدادات عند الحاجة".into();
            }
        }
    }
    // Encrypted payload and legacy file share the keys/nuvio shape.
    let src = secret.as_ref().unwrap_or(&v);
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.secure_note = secure_note;
        s.secure_blob_kept = blob_kept;
        if let Some(o) = v["toggles"].as_object() {
            for (k, val) in o {
                s.toggles.insert(k.clone(), val.as_bool().unwrap_or(false));
            }
        }
        if let Some(o) = src["keys"].as_object() {
            for (k, val) in o {
                let val = val.as_str().unwrap_or("");
                if !val.is_empty() { s.keys.insert(k.clone(), val.into()); }
            }
        }
        if let Some(o) = v["pins"].as_object() {
            for (k, val) in o {
                s.pins.insert(k.clone(), val.as_str().unwrap_or("").into());
            }
        }
        if let Some(a) = v["library"].as_array() {
            s.library = a.iter().filter_map(|x| x.as_i64().map(|n| n as i32)).collect();
        }
        if let Some(a) = v["history"].as_array() {
            s.history = a.iter().filter_map(|x| x.as_i64().map(|n| n as i32)).collect();
        }
        s.profile = v["profile"].as_str().unwrap_or("").into();
        s.identity = v["identity"].as_i64().unwrap_or(0).clamp(0, 4) as i32;
        if src["nuvio"].is_object() {
            let n = &src["nuvio"];
            let session = net::NuvioSession {
                backend: n["backend"].as_str().unwrap_or("").into(),
                publishable_key: n["key"].as_str().unwrap_or("").into(),
                access_token: n["access"].as_str().unwrap_or("").into(),
                refresh_token: n["refresh"].as_str().unwrap_or("").into(),
                user_id: n["user"].as_str().unwrap_or("").into(),
                email: n["email"].as_str().unwrap_or("").into(),
            };
            // An empty-field session is not a login.
            if !session.backend.is_empty() && !session.publishable_key.is_empty()
                && !session.access_token.is_empty() && !session.refresh_token.is_empty()
                && !session.user_id.is_empty() {
                s.nuvio = Some(session);
            }
        }
        if let Some(a) = v["addons"].as_array() {
            s.addons = a.iter().filter_map(|x| x.as_str().map(|t| t.to_string())).collect();
        }
        if let Some(a) = v["downloads"].as_array() {
            s.downloads = a
                .iter()
                .map(|d| Download {
                    name: d["name"].as_str().unwrap_or("").into(),
                    url: d["url"].as_str().unwrap_or("").into(),
                    path: d["path"].as_str().unwrap_or("").into(),
                    done: d["done"].as_u64().unwrap_or(0),
                    total: d["total"].as_u64().unwrap_or(0),
                    running: false,
                    finished: d["finished"].as_bool().unwrap_or(false),
                    headers: d["headers"].as_array().map(|rows| rows.iter()
                        .filter_map(|r| Some((r[0].as_str()?.to_string(), r[1].as_str()?.to_string())))
                        .collect()).unwrap_or_default(),
                })
                .collect();
        }
    }
    if legacy_plain {
        persist(st);
    }
}

const TOGGLES: &[(&str, &str, &str, bool)] = &[
    ("key_tmdb", "تشغيل TMDB", "إيقافه يعطّل الكتالوج والبحث والتفاصيل حتى لو المفتاح موجود", true),
    ("key_gemini", "تشغيل Gemini — مساعد Falcon", "إيقافه يعطّل مساعد Falcon والبحث بالوصف حتى لو المفتاح موجود", true),
    ("key_simkl", "تشغيل Simkl", "إيقافه يعطّل ربط Simkl ومزامنته حتى لو المعرّف موجود", true),
    ("key_mdblist", "تشغيل MDBList", "إيقافه يعطّل مزامنة MDBList حتى لو المفتاح موجود", true),
    ("key_youtube", "تشغيل يوتيوب", "بحث ورائج وتشغيل بلا إعلانات وبلا مفتاح؛ إيقافه يعطّل يوتيوب كله", true),
    ("live_health", "فحص صحة القنوات", "يُفحص البث تلقائيًا وتُخفى القنوات المعطلة", true),
    ("skip_intro", "تخطي المقدمات", "زر تخطي عند توفر بيانات المقدمة", true),
    ("downloads_resume", "استئناف التنزيلات", "إكمال التنزيل من حيث توقف", true),
    ("legacy_vo", "مسار المشغّل القديم", "تشغيله يمرر مسار العرض القديم للمشغّل عند كل تشغيل، ويُستخدم عند تعطل المسار الجديد", false),
];

fn toggle_on(s: &State, key: &str) -> bool {
    if let Some(v) = s.toggles.get(key) {
        return *v;
    }
    // migration: the old "companion" switch becomes the Gemini key switch
    if key == "key_gemini" {
        if let Some(v) = s.toggles.get("companion") {
            return *v;
        }
    }
    TOGGLES.iter().find(|t| t.0 == key).map(|t| t.3).unwrap_or(false)
}

/// A key's feature is on only when its settings switch is on.
fn key_on(s: &State, name: &str) -> bool {
    toggle_on(s, &format!("key_{name}"))
}

/// Effective key value: empty when the switch is off, so the feature
/// stays disabled even though the stored key remains saved. Keys exist
/// only from in-app entry; nothing is baked in at build time.
fn effective_key(s: &State, name: &str) -> String {
    if !key_on(s, name) {
        return String::new();
    }
    s.keys.get(name).cloned().unwrap_or_default()
}

/// Full diagnostics text (page 26, copy-diag, share-diag): lengths only
/// for keys, never values; last-exit reason and any Keystore failure
/// are stated plainly.
fn build_diag(s: &State) -> String {
    let up = s.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
    let counters: Vec<String> = s.counters.iter()
        .map(|(k, v)| format!("{k}: {v}")).collect();
    let secure = if s.secure_note.is_empty() {
        "المفاتيح وجلسة Nuvio: مشفرة بـAndroid Keystore ‏(AES/GCM) في keys_enc، ولا تُحفظ نصًا صريحًا".to_string()
    } else {
        format!("تنبيه التشفير: {}", s.secure_note)
    };
    let exit = if s.last_exit.is_empty() {
        "آخر إغلاق: لا سجل متاح من النظام (يتطلب Android 11 فأحدث)".to_string()
    } else {
        s.last_exit.clone()
    };
    format!(
        "المنصة: Rust + Slint (Femtovg) + مشغّل أندرويد الأصلي\nالهدف: ١٢٠ إطارًا فأكثر، حركة تحويل وشفافية فقط، صفوف افتراضية\nزمن الجلسة: {up} ثانية\nالكتالوج: {} عملًا ({})\nالقنوات: {} · الإضافات: {} · التنزيلات: {}\nعدادات الشبكة: {}\nالمفاتيح: أطوال فقط — TMDB {} · Gemini {} · Simkl {} · MDBList {} · YouTube {}\n{secure}\n{exit}",
        s.catalogue.len(),
        s.catalogue_source.clone(),
        s.channels.len(),
        s.addons.len(),
        s.downloads.len(),
        if counters.is_empty() { "لا طلبات بعد".into() } else { counters.join(" · ") },
        effective_key(s, "tmdb").len(),
        effective_key(s, "gemini").len(),
        effective_key(s, "simkl").len(),
        effective_key(s, "mdblist").len(),
        effective_key(s, "youtube").len(),
    )
}

/// Genre tokens split on both separators used by TMDB (·) and addons (،).
fn genre_tokens(genres: &str) -> Vec<String> {
    genres.split(|c| c == '·' || c == '،' || c == ',')
        .map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).collect()
}

fn genre_match(genres: &str, want: &str) -> bool {
    let want = want.trim();
    genre_tokens(genres).iter().any(|g| {
        g == want
            || (want == "حركة" && g == "أكشن")
            || (want == "أكشن" && g == "حركة")
    })
}

/// True when a YouTube result title actually names the work/song, so the
/// first search hit is never played blind.
fn yt_title_matches(needle: &str, result_title: &str) -> bool {
    let norm = |t: &str| t.to_lowercase().chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
    let (n, r) = (norm(needle), norm(result_title));
    if n.is_empty() || r.is_empty() { return false; }
    if r.contains(&n) { return true; }
    let words: Vec<&str> = n.split_whitespace().filter(|w| w.chars().count() > 2).collect();
    !words.is_empty() && words.iter().all(|w| r.split_whitespace().any(|x| x == *w))
}

fn poster_image(bytes: &[u8]) -> Option<Image> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    let buf = SharedPixelBuffer::clone_from_slice(img.as_raw(), w, h);
    Some(Image::from_rgba8(buf))
}

fn to_item(s: &State, t: &Title) -> Item {
    let poster = s
        .poster_bytes
        .get(&t.poster)
        .and_then(|b| poster_image(b));
    Item {
        id: t.id,
        title: t.name.clone().into(),
        sub: format!("{} · {}", t.year, t.genres).into(),
        meta: t.story.clone().into(),
        badge: t.source.clone().into(),
        hue: Color::from_rgb_u8((t.hue >> 16) as u8, (t.hue >> 8) as u8, t.hue as u8),
        progress: t.progress,
        rating: if t.rating > 0.0 { format!("★ {:.1}", t.rating).into() } else { "".into() },
        has_poster: poster.is_some(),
        poster: poster.unwrap_or_default(),
    }
}

fn line(id: i32, title: String, sub: String, meta: String, badge: String, ok: bool, progress: f32) -> Line {
    Line {
        id,
        title: title.into(),
        sub: sub.into(),
        meta: meta.into(),
        badge: badge.into(),
        ok,
        progress,
    }
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn find_title<'a>(s: &'a State, id: i32) -> Option<&'a Title> {
    s.catalogue.iter().find(|t| t.id == id)
}

fn refresh_home(ui: &AppWindow, st: &Shared) {
    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
    // s.hero always names the hero actually displayed.
    s.hero = find_title(&s, s.hero).map(|t| t.id)
        .or_else(|| s.catalogue.first().map(|t| t.id)).unwrap_or(0);
    let hero = find_title(&s, s.hero);
    if let Some(h) = hero {
        ui.set_hero_title(h.name.clone().into());
        ui.set_hero_meta(format!("{} · {} · ★ {:.1}", h.year, h.genres, h.rating).into());
        ui.set_hero_sub(h.story.clone().into());
        ui.set_hero_why(format!(
            "{} من عام {} بتقييم ★ {:.1} — {}",
            h.genres, h.year, h.rating,
            if h.rating >= 8.0 { "من أقوى ما في الكتالوج الآن." } else { "اختيار الليلة من عين الصقر." }
        ).into());
        ui.set_hero_hue(Color::from_rgb_u8((h.hue >> 16) as u8, (h.hue >> 8) as u8, h.hue as u8));
        let p = s.poster_bytes.get(&h.background).or_else(|| s.poster_bytes.get(&h.poster)).and_then(|b| poster_image(b));
        ui.set_hero_has_poster(p.is_some());
        if let Some(p) = p {
            ui.set_hero_poster(p);
        }
    }
    if hero.is_none() {
        ui.set_hero_title("Falcon".into());
        ui.set_hero_meta("لا كتالوج بعد".into());
        ui.set_hero_sub("يُسجَّل الدخول إلى Nuvio لتُسحب كتالوجات الإضافات فعليًا، أو يُضاف مفتاح TMDB من الإعدادات داخل التطبيق. المباشر والرياضة ويوتيوب تعمل دون حساب.".into());
        ui.set_hero_why("لا بيانات تجريبية في Falcon: كل ما يظهر هنا مسحوب فعليًا من إضافات الحساب أو TMDB.".into());
        ui.set_hero_has_poster(false);
    }
    ui.set_has_catalogue(!s.catalogue.is_empty());
    ui.set_sample_note(s.catalogue_source.clone().into());
    let row = |title: &str, items: Vec<Item>| RowData {
        title: title.into(),
        items: model(items),
    };
    let mut cont_titles: Vec<&Title> = s.catalogue.iter()
        .filter(|t| t.progress > 0.0).collect();
    cont_titles.sort_by_key(|t| std::cmp::Reverse(t.last_watched));
    let cont: Vec<Item> = cont_titles.iter().map(|t| to_item(&s, t)).collect();
    let mut top: Vec<&Title> = s.catalogue.iter().collect();
    top.sort_by(|a, b| b.rating.partial_cmp(&a.rating).unwrap_or(std::cmp::Ordering::Equal));
    let mut rows = Vec::new();
    if !cont.is_empty() { rows.push(row("متابعة المشاهدة", cont)); }
    if !s.home_rows_data.is_empty() {
        // Real addon catalog rows, in the account's addon order.
        for (name, ids) in &s.home_rows_data {
            let items: Vec<Item> = ids.iter()
                .filter_map(|id| find_title(&s, *id))
                .map(|t| to_item(&s, t)).collect();
            if !items.is_empty() { rows.push(row(name, items)); }
        }
    } else if !s.catalogue.is_empty() {
        rows.push(row("الأعلى حدّة عين", top.iter().take(10).map(|t| to_item(&s, t)).collect()));
        rows.push(row("أفلام", s.catalogue.iter().filter(|t| t.kind == "movie").map(|t| to_item(&s, t)).collect()));
        rows.push(row("مسلسلات", s.catalogue.iter().filter(|t| t.kind == "series").map(|t| to_item(&s, t)).collect()));
    }
    ui.set_home_rows(model(rows));
}

fn refresh_grid(ui: &AppWindow, st: &Shared, kind: &str, title: &str) {
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    ui.set_grid_title(title.into());
    ui.set_grid_items(model(
        s.catalogue.iter().filter(|t| t.kind == kind).map(|t| to_item(&s, t)).collect(),
    ));
}

fn refresh_selected(ui: &AppWindow, st: &Shared) {
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    let Some(t) = find_title(&s, s.selected) else { return };
    ui.set_chapters(model(
        ["الحلقات","المصادر","لماذا قد يعجب","القصة","الطاقم","الشركات","الوسائط","التفاصيل","مقترحات","الموسيقى"]
            .iter().map(|c| slint::SharedString::from(*c)).collect::<Vec<_>>()));
    ui.set_sel_title(t.name.clone().into());
    ui.set_sel_meta(format!("{} · {} · ★ {:.1} · {}", t.year, t.genres, t.rating, t.studio).into());
    ui.set_sel_sub(t.story.clone().into());
    ui.set_sel_story(t.story.clone().into());
    ui.set_sel_why(format!(
        "لمن يميل إلى {} من عام {}: تقييمه ★ {:.1}، ومن إنتاج {}. {}",
        t.genres, t.year, t.rating, t.studio,
        if t.rating >= 8.0 { "عملٌ عالي التقييم يستحق الانقضاض عليه." }
        else if t.rating >= 7.0 { "اختيار متوازن لليلة مشاهدة رصينة." }
        else { "يُجرَّب لمن يعشق هذا النوع تحديدًا." }
    ).into());
    ui.set_suggestions(model(s.catalogue.iter()
        .filter(|x| x.id != t.id
            && genre_tokens(&t.genres).iter().any(|g| genre_match(&x.genres, g)))
        .take(10).map(|x| to_item(&s, x)).collect::<Vec<_>>()));
    ui.set_sel_hue(Color::from_rgb_u8((t.hue >> 16) as u8, (t.hue >> 8) as u8, t.hue as u8));
    let p = s.poster_bytes.get(&t.background).or_else(|| s.poster_bytes.get(&t.poster)).and_then(|b| poster_image(b));
    ui.set_sel_has_poster(p.is_some());
    if let Some(p) = p {
        ui.set_sel_poster(p);
    }
    ui.set_sel_in_library(s.library.contains(&t.id));
    ui.set_episodes(model(
        t.episodes
            .iter()
            .map(|e| {
                line(
                    (e.season.max(1) * 1000 + e.n) as i32,
                    format!("م{} · {} — {}", e.season.max(1), e.n, e.name),
                    format!("★ {:.1}{}", e.rating, if e.filler { " · حشو" } else { "" }),
                    e.aired.clone(),
                    if e.filler { "حشو".into() } else { format!("★ {:.1}", e.rating) },
                    !e.filler,
                    0.0,
                )
            })
            .collect(),
    ));
    ui.set_cast(model(
        t.cast
            .iter()
            .enumerate()
            .map(|(i, (name, role))| line(i as i32, name.clone(), role.clone(), String::new(), String::new(), true, 0.0))
            .collect(),
    ));
    ui.set_studio_name(if t.studio.is_empty() { "الشركة المنتجة".into() } else { t.studio.clone().into() });
    ui.set_studio_sub(format!("إنتاجات {} في الكتالوج الحالي", t.studio).into());
    refresh_sources(ui, &s);
}

fn refresh_sources(ui: &AppWindow, s: &State) {
    ui.set_sources(model(
        s.sources
            .iter()
            .enumerate()
            .map(|(i, src)| {
                line(
                    i as i32,
                    format!("{}{}", src.name, if src.cached { " ⚡" } else { "" }),
                    format!("{} · {}{}", src.addon, src.title,
                        if src.arabic { " · عربي" } else { "" }),
                    src.size.clone(),
                    if src.quality.is_empty() { "Nuvio".into() } else { src.quality.clone() },
                    true,
                    0.0,
                )
            })
            .collect(),
    ));
}

fn refresh_channels(ui: &AppWindow, st: &Shared) {
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    let hide_dead = toggle_on(&s, "live_health");
    ui.set_live_country(s.country.clone().into());
    ui.set_channels(model(
        s.channels
            .iter()
            .enumerate()
            .filter(|(_, c)| !(hide_dead && c.health == Some(false)))
            .take(200)
            .map(|(i, c)| {
                let now_next = if c.now.is_empty() {
                    c.group.clone()
                } else {
                    format!("الآن: {} · التالي: {}", c.now, c.next)
                };
                line(
                    i as i32,
                    c.name.clone(),
                    now_next,
                    match c.health {
                        Some(true) => "سليمة".into(),
                        Some(false) => "معطلة".into(),
                        None => "لم تُفحص".into(),
                    },
                    if c.region_locked { "حظر منطقة".into() } else { String::new() },
                    c.health != Some(false),
                    0.0,
                )
            })
            .collect(),
    ));
}

fn refresh_simple(ui: &AppWindow, st: &Shared) {
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    ui.set_matches(model(
        s.matches
            .iter()
            .enumerate()
            .map(|(i, m)| line(i as i32, m.title.clone(), m.sub.clone(), m.meta.clone(),
                if m.live { "مباشر".into() } else { String::new() }, m.live, 0.0))
            .collect(),
    ));
    ui.set_tracks(model(
        s.tracks
            .iter()
            .enumerate()
            .map(|(i, t)| line(i as i32, t.title.clone(), format!("{} · {}", t.artist, t.album),
                "معاينة".into(), String::new(), !t.preview.is_empty(), 0.0))
            .collect(),
    ));
    ui.set_yt_items(model(
        s.yt.iter()
            .enumerate()
            .map(|(i, (t, ch, _))| line(i as i32, t.clone(), ch.clone(), String::new(), "يوتيوب".into(), true, 0.0))
            .collect(),
    ));
    ui.set_ost_items(model(
        s.ost.iter().enumerate()
            .map(|(i, (t, sub, _, audio))| line(i as i32, t.clone(), sub.clone(),
                if *audio { "صوت".into() } else { "تشغيل".into() },
                String::new(), true, 0.0))
            .collect(),
    ));
    ui.set_files(model(
        s.files
            .iter()
            .enumerate()
            .map(|(i, (name, path, size))| line(i as i32, name.clone(), path.clone(),
                format!("{:.1} MB", *size as f64 / 1e6), String::new(), true, 0.0))
            .collect(),
    ));
    ui.set_downloads(model(
        s.downloads
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let pct = if d.total > 0 { d.done as f32 / d.total as f32 } else { 0.0 };
                line(
                    i as i32,
                    d.name.clone(),
                    format!(
                        "{} · {:.1}/{:.1} MB",
                        if d.finished { "اكتمل" } else if d.running { "يُنزَّل" } else { "متوقف — يُستأنف باللمس" },
                        d.done as f64 / 1e6,
                        d.total as f64 / 1e6
                    ),
                    format!("{}٪", (pct * 100.0) as i32),
                    String::new(),
                    d.finished || d.running,
                    pct.max(0.01),
                )
            })
            .collect(),
    ));
    ui.set_library(model(
        s.library
            .iter()
            .filter_map(|id| find_title(&s, *id))
            .map(|t| line(t.id, t.name.clone(), format!("{} · {}", t.year, t.genres),
                format!("★ {:.1}", t.rating), String::new(), true, t.progress))
            .collect(),
    ));
    ui.set_upcoming(model(
        s.catalogue
            .iter()
            .filter(|t| !t.upcoming.is_empty())
            .map(|t| line(t.id, t.name.clone(), format!("إصدار {}", t.upcoming),
                days_until(&t.upcoming), "قادم".into(), true, 0.0))
            .collect(),
    ));
    ui.set_toggles(model(
        TOGGLES
            .iter()
            .map(|(k, title, sub, _)| Toggle {
                key: (*k).into(),
                title: (*title).into(),
                sub: (*sub).into(),
                on: toggle_on(&s, k),
            })
            .collect(),
    ));
    // taste bars from library + history genres
    let genres = ["دراما", "حركة", "خيال علمي", "كوميديا"];
    let mut counts = [0f32; 4];
    for id in s.library.iter().chain(s.history.iter()) {
        if let Some(t) = find_title(&s, *id) {
            for (i, g) in genres.iter().enumerate() {
                if genre_match(&t.genres, g) {
                    counts[i] += 1.0;
                }
            }
        }
    }
    let max = counts.iter().cloned().fold(1.0f32, f32::max);
    let bars: Vec<f32> = if counts.iter().sum::<f32>() == 0.0 {
        vec![0.0, 0.0, 0.0, 0.0]
    } else {
        counts.iter().map(|c| (c / max).max(0.08)).collect()
    };
    ui.set_taste_bars(model(bars));
    ui.set_taste_text(
        if s.library.is_empty() {
            "تُبنى اللوحة من القائمة وسجل المشاهدة — تُضاف أعمال لتصبح أدق.".into()
        } else {
            format!("بُنيت من {} عملًا في القائمة والسجل.", s.library.len() + s.history.len()).into()
        },
    );
    ui.set_profile_name(if s.profile.is_empty() { "Zoro".into() } else { s.profile.clone().into() });
    ui.set_now_track(s.music_title.clone().into());
    ui.set_music_playing(s.music_playing);
    ui.set_diag_text(s.diag.clone().into());
}

fn days_until(date: &str) -> String {
    let parts: Vec<i64> = date.split('-').filter_map(|p| p.parse().ok()).collect();
    if parts.len() != 3 {
        return String::new();
    }
    let days = |y: i64, m: i64, d: i64| -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64 / 86400)
        .unwrap_or(0);
    let diff = days(parts[0], parts[1], parts[2]) - days(1970, 1, 1) - now;
    if diff < 0 {
        "صدر".into()
    } else if diff == 0 {
        "اليوم".into()
    } else {
        format!("بعد {diff} يومًا")
    }
}

fn toast(ui: &AppWindow, msg: &str) {
    ui.set_toast(msg.into());
    // Auto-hide: a toast must never linger (e.g. «حُفظ الرمز» stayed forever).
    let weak = ui.as_weak();
    let shown = msg.to_string();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(3500));
        spawn_ui(weak, move |ui| {
            if ui.get_toast().as_str() == shown {
                ui.set_toast("".into());
            }
        });
    });
}

fn spawn_ui<F>(weak: slint::Weak<AppWindow>, f: F)
where
    F: FnOnce(AppWindow) + Send + 'static,
{
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            f(ui);
        }
    });
}

// ---------------- background fetchers ----------------
fn fetch_posters(st: &Shared, weak: slint::Weak<AppWindow>) {
    let paths: Vec<String> = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        let mut v: Vec<String> = s.catalogue.iter()
            .flat_map(|t| [t.poster.clone(), t.background.clone()])
            .filter(|p| !p.is_empty()).collect();
        v.sort(); v.dedup(); v
    };
    if paths.is_empty() {
        return;
    }
    let st2 = st.clone();
    std::thread::spawn(move || {
        for p in paths.iter().take(140) {
            if st2.lock().unwrap_or_else(|e| e.into_inner()).poster_bytes.contains_key(p) {
                continue;
            }
            let url = if p.starts_with("http") { p.clone() } else { format!("https://image.tmdb.org/t/p/w500{p}") };
            if let Ok(bytes) = net::get_bytes(&url) {
                st2.lock().unwrap_or_else(|e| e.into_inner()).poster_bytes.insert(p.clone(), bytes);
            }
        }
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            refresh_home(&ui, &st3);
            refresh_selected(&ui, &st3);
        });
    });
}

fn fetch_tmdb(st: &Shared, weak: slint::Weak<AppWindow>) {
    let key = effective_key(&st.lock().unwrap_or_else(|e| e.into_inner()), "tmdb");
    if key.is_empty() {
        spawn_ui(weak, move |ui| ui.set_busy(false));
        return;
    }
    let st2 = st.clone();
    std::thread::spawn(move || match net::tmdb_catalogue(&key) {
        Ok(cat) => {
            {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                for t in cat {
                    if !s.catalogue.iter().any(|x| x.tmdb_id == t.tmdb_id && x.kind == t.kind) {
                        s.catalogue.push(t);
                    }
                }
                if s.hero == 0 { s.hero = s.catalogue.first().map(|t| t.id).unwrap_or(0); }
                if s.catalogue_source.is_empty() {
                    s.catalogue_source = "كتالوج TMDB بالعربية أولًا".into();
                } else if !s.catalogue_source.contains("TMDB") {
                    s.catalogue_source = format!("{} + TMDB", s.catalogue_source);
                }
            }
            bump(&st2, "tmdb");
            let st3 = st2.clone();
            let weak2 = weak.clone();
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                refresh_home(&ui, &st3);
                refresh_simple(&ui, &st3);
                toast(&ui, "فُعّل كتالوج TMDB بالعربية");
            });
            fetch_posters(&st2, weak2);
        }
        Err(e) => spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(format!("TMDB: {e}").into());
        }),
    });
}

/// The actual pull: manifests -> catalogs -> home rows, plus account
/// continue-watching. No sample data anywhere; failure is an honest
/// empty state with the reason.
fn fetch_addon_catalogue(st: &Shared, weak: slint::Weak<AppWindow>) {
    let (urls, session) = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        (s.addons.clone(), s.nuvio.as_ref().map(|n| net::NuvioSession {
            backend: n.backend.clone(), publishable_key: n.publishable_key.clone(),
            access_token: n.access_token.clone(), refresh_token: n.refresh_token.clone(),
            user_id: n.user_id.clone(), email: n.email.clone(),
        }))
    };
    if urls.is_empty() {
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status("لا إضافات محفوظة في حساب Nuvio — يُسجَّل الدخول لتُسحب إضافات الحساب".into());
        });
        return;
    }
    let st2 = st.clone();
    std::thread::spawn(move || {
        // Refresh only on an auth rejection (401/403), never on any error.
        let mut urls = urls;
        let mut session = session;
        let mut note = String::new();
        if let Some(sess) = &session {
            match net::nuvio_addons(sess) {
                Ok(fresh_urls) => { if !fresh_urls.is_empty() { urls = fresh_urls; } }
                Err(e) if e.starts_with("401:") || e.starts_with("403:") => {
                    match net::nuvio_refresh(sess) {
                        Ok((access, refresh)) => {
                            let fresh = net::NuvioSession {
                                backend: sess.backend.clone(),
                                publishable_key: sess.publishable_key.clone(),
                                access_token: access, refresh_token: refresh,
                                user_id: sess.user_id.clone(), email: sess.email.clone(),
                            };
                            // Save the rotated tokens immediately, before
                            // any further request can fail and lose them.
                            {
                                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                                s.nuvio = Some(net::NuvioSession {
                                    backend: fresh.backend.clone(),
                                    publishable_key: fresh.publishable_key.clone(),
                                    access_token: fresh.access_token.clone(),
                                    refresh_token: fresh.refresh_token.clone(),
                                    user_id: fresh.user_id.clone(), email: fresh.email.clone(),
                                });
                            }
                            persist(&st2);
                            match net::nuvio_addons(&fresh) {
                                Ok(fresh_urls) => {
                                    if !fresh_urls.is_empty() { urls = fresh_urls; }
                                    st2.lock().unwrap_or_else(|e| e.into_inner()).addons = urls.clone();
                                    persist(&st2);
                                }
                                Err(e2) => note = format!(" · تعذّر تحديث قائمة الإضافات: {e2}"),
                            }
                            session = Some(fresh);
                        }
                        Err(e2) => note = format!(" · تعذّر تجديد جلسة Nuvio: {e2}"),
                    }
                }
                Err(e) => note = format!(" · تعذّر تحديث قائمة الإضافات: {e}"),
            }
        }
        let (addons, failed) = net::fetch_addons(&urls);
        let (titles, rows, answered) = net::addon_catalogue(&addons);
        let progress = session.as_ref().map(|s| net::nuvio_progress(s)).unwrap_or_default();
        let n_addons = addons.len();
        let n_titles = titles.len();
        {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            s.addon_infos = addons.clone();
            for t in titles {
                if let Some(existing) = s.catalogue.iter_mut().find(|x| x.id == t.id) {
                    *existing = t;
                } else {
                    s.catalogue.push(t);
                }
            }
            s.home_rows_data = rows;
            let mut placeholders: Vec<Title> = Vec::new();
            for (cid, typ, vid, frac, at, pos_secs) in &progress {
                if let Some(t) = s.catalogue.iter_mut()
                    .find(|t| &t.content_id == cid || &t.imdb == cid) {
                    t.progress = *frac;
                    t.last_watched = *at;
                    t.resume_secs = *pos_secs;
                    t.resume_video_id = vid.clone();
                } else {
                    // Never silently drop continue-watching: a temporary
                    // title from the content id, enriched by addon meta.
                    placeholders.push(Title {
                        id: {
                            let mut h: u64 = 0xcbf29ce484222325;
                            for b in format!("{typ}:{cid}").bytes() {
                                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
                            }
                            (h % 900_000_000) as i32 + 1
                        },
                        name: cid.clone(), original: String::new(),
                        kind: match typ.as_str() {
                            "movie" => "movie", "anime" => "anime", _ => "series",
                        },
                        year: 0, rating: 0.0, genres: String::new(),
                        story: String::new(), hue: 0x1c2438,
                        imdb: if cid.starts_with("tt") { cid.clone() } else { String::new() },
                        tmdb_id: 0, poster: String::new(), background: String::new(),
                        logo: String::new(), content_id: cid.clone(),
                        source: "متابعة المشاهدة".into(), cast: Vec::new(),
                        studio: String::new(), episodes: Vec::new(),
                        progress: *frac, upcoming: String::new(),
                        last_watched: *at, resume_secs: *pos_secs,
                        resume_video_id: vid.clone(),
                    });
                }
            }
            drop(s);
            for mut t in placeholders {
                net::addon_meta(&addons, &mut t);
                if t.name == t.content_id {
                    t.name = format!("عمل قيد المشاهدة ({})", t.content_id);
                }
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                if !s.catalogue.iter().any(|x| x.id == t.id) {
                    s.catalogue.push(t);
                }
            }
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if s.hero == 0 || find_title(&s, s.hero).is_none() {
                s.hero = s.home_rows_data.first()
                    .and_then(|(_, ids)| ids.first().copied())
                    .or_else(|| s.catalogue.first().map(|t| t.id)).unwrap_or(0);
            }
            s.catalogue_source = format!(
                "سحب فعلي من {n_addons} إضافة في حساب Nuvio · {answered} كتالوجًا أجاب · {n_titles} عملًا{}{note}",
                if failed.is_empty() { String::new() }
                else { format!(" · تعذّرت {} إضافة", failed.len()) });
        }
        bump(&st2, "addons");
        let st3 = st2.clone();
        let weak2 = weak.clone();
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            refresh_home(&ui, &st3);
            refresh_simple(&ui, &st3);
            toast(&ui, &format!("سُحب فعليًا {n_titles} عملًا من {n_addons} إضافة"));
        });
        fetch_posters(&st2, weak2);
    });
}

fn fetch_channels(st: &Shared, weak: slint::Weak<AppWindow>, country: &str) {
    let code = match country {
        "السعودية" => "sa",
        "الإمارات" => "ae",
        "مصر" => "eg",
        "الكويت" => "kw",
        "قطر" => "qa",
        "الكل" => "",
        _ => "sa",
    };
    let gen = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.country = country.to_string();
        s.gen_channels += 1;
        s.gen_channels
    };
    let st2 = st.clone();
    std::thread::spawn(move || match net::iptv_country(code) {
        Ok(chans) => {
            let n = chans.len();
            {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                if s.gen_channels != gen { return; } // stale reply
                s.channels = chans;
            }
            bump(&st2, "iptv");
            let st3 = st2.clone();
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status(format!("جُلبت {n} قناة من iptv-org").into());
                refresh_channels(&ui, &st3);
            });
        }
        Err(e) => {
            if st2.lock().unwrap_or_else(|e| e.into_inner()).gen_channels != gen { return; }
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status(format!("تعذر جلب القنوات: {e}").into());
            })
        }
    });
}

fn health_check(st: &Shared, weak: slint::Weak<AppWindow>) {
    let urls: Vec<(String, Vec<(String, String)>)> = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.channels.iter().take(80).map(|c| (c.url.clone(), c.headers.clone())).collect()
    };
    let st2 = st.clone();
    std::thread::spawn(move || {
        let chunks: Vec<Vec<(String, Vec<(String, String)>)>> =
            urls.chunks(10).map(|c| c.to_vec()).collect();
        let mut handles = Vec::new();
        for chunk in chunks {
            let st3 = st2.clone();
            handles.push(std::thread::spawn(move || {
                for (url, headers) in chunk {
                    let ok = net::check_stream(&url, &headers);
                    // Verdict binds to the URL, never to a stale index.
                    let mut s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    for c in s.channels.iter_mut().filter(|c| c.url == url) {
                        c.health = Some(ok);
                    }
                }
            }));
        }
        for h in handles {
            let _ = h.join();
        }
        bump(&st2, "health");
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            refresh_channels(&ui, &st3);
            toast(&ui, "اكتمل فحص صحة القنوات، وأُخفيت المعطلة");
        });
    });
}

fn fetch_sports(st: &Shared, weak: slint::Weak<AppWindow>, league: &str) {
    let path = match league {
        "الدوري السعودي" => "soccer/ksa.1",
        "دوري الأبطال" => "soccer/uefa.champions",
        "كرة السلة" => "basketball/nba",
        _ => "soccer/eng.1",
    }
    .to_string();
    let st2 = st.clone();
    std::thread::spawn(move || match net::espn_scores(&path) {
        Ok(m) => {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            s.matches = m;
            s.sport_at = Some(Instant::now());
            drop(s);
            bump(&st2, "espn");
            let st3 = st2.clone();
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                refresh_simple(&ui, &st3);
            });
        }
        Err(e) => spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(format!("تعذر جلب النتائج: {e}").into());
        }),
    });
}

fn fetch_music(st: &Shared, weak: slint::Weak<AppWindow>, query: Option<String>) {
    let st2 = st.clone();
    std::thread::spawn(move || match net::deezer_tracks(query.as_deref()) {
        Ok(t) => {
            st2.lock().unwrap_or_else(|e| e.into_inner()).tracks = t;
            bump(&st2, "deezer");
            let st3 = st2.clone();
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                refresh_simple(&ui, &st3);
            });
        }
        Err(e) => spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(format!("تعذر جلب الموسيقى: {e}").into());
        }),
    });
}

fn fetch_sources(st: &Shared, weak: slint::Weak<AppWindow>) {
    let (addons, title, ep, season, tmdb_key, gen) = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.gen_sources += 1;
        (s.addon_infos.clone(),
         find_title(&s, s.selected).cloned(),
         s.episode.max(1), s.season.max(1),
         effective_key(&s, "tmdb"),
         s.gen_sources)
    };
    let Some(mut title) = title else {
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status("لا عمل محدد لجلب مصادره".into());
        });
        return;
    };
    let st2 = st.clone();
    std::thread::spawn(move || {
        if addons.is_empty() {
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status("لا إضافات مسحوبة بعد — يُسجَّل الدخول إلى Nuvio لتُجلب إضافات الحساب فعليًا.".into());
            });
            return;
        }
        // TMDB details first (imdb id, Arabic story/cast), then addon meta
        // for real episodes with the exact video ids addons serve.
        if !tmdb_key.is_empty() && title.tmdb_id > 0 {
            net::tmdb_details(&tmdb_key, &mut title);
            if title.content_id.is_empty() { title.content_id = title.imdb.clone(); }
        }
        net::addon_meta(&addons, &mut title);
        let typ = title.kind; // anime stays anime in meta/stream/subtitles
        let video_id = if typ == "movie" {
            if title.content_id.is_empty() { title.imdb.clone() } else { title.content_id.clone() }
        } else {
            title.episodes.iter()
                .find(|e| e.season == season && e.n == ep)
                .map(|e| e.video_id.clone())
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| {
                    let base = if title.content_id.is_empty() { &title.imdb } else { &title.content_id };
                    format!("{base}:{season}:{ep}")
                })
        };
        if video_id.is_empty() || video_id.starts_with(':') {
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status("لا معرّف محتوى لهذا العمل — يُضاف مفتاح TMDB من الإعدادات أو يُفتح من كتالوج إضافة.".into());
            });
            return;
        }
        let (sources, unplayable) = net::addon_streams(&addons, typ, &video_id);
        let subs = net::addon_subtitles(&addons, typ, &video_id);
        let (n, n_subs, n_addons) = (sources.len(), subs.len(), addons.len());
        {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if s.gen_sources != gen || s.selected != title.id { return; } // stale
            if let Some(slot) = s.catalogue.iter_mut().find(|x| x.id == title.id) {
                let (progress, last_watched, resume_secs, resume_video_id) =
                    (slot.progress, slot.last_watched, slot.resume_secs, slot.resume_video_id.clone());
                *slot = title.clone();
                slot.progress = progress;
                slot.last_watched = last_watched;
                slot.resume_secs = resume_secs;
                slot.resume_video_id = resume_video_id;
            }
            s.current_video_id = video_id.clone();
            s.sources = sources;
            s.subtitles = subs;
        }
        bump(&st2, "sources");
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(if n == 0 && unplayable > 0 {
                format!("رجع {unplayable} مصدرًا بصيغة infoHash/رابط خارجي لا تُشغَّل داخل التطبيق، ولا مصدر مباشر لهذا العمل")
            } else if n == 0 {
                format!("سُئلت {n_addons} إضافة ولم ترجع أي مصدر لهذا العمل — قد لم يصدر بعد أو لا تغطيه الإضافات")
            } else if unplayable > 0 {
                format!("جُلب {n} مصدرًا مباشرًا و{n_subs} ترجمة، و{unplayable} مصدر infoHash/خارجي لا يُشغَّل داخل التطبيق")
            } else {
                format!("جُلب {n} مصدرًا و{n_subs} ترجمة فعليًا من إضافات Nuvio")
            }.into());
            refresh_selected(&ui, &st3);
        });
    });
}

// ---------------- downloads (resumable) ----------------
fn start_download(st: &Shared, weak: slint::Weak<AppWindow>, idx: usize) {
    let (url, path, done, headers) = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = s.downloads.get_mut(idx) else { return };
        if d.running || d.finished {
            return;
        }
        d.running = true;
        let out = (d.url.clone(), d.path.clone(), d.done, d.headers.clone());
        let flag = Arc::new(AtomicBool::new(true));
        s.dl_flags.insert(idx, flag);
        out
    };
    let Some(flag) = st.lock().unwrap_or_else(|e| e.into_inner()).dl_flags.get(&idx).cloned()
    else { return };
    let st2 = st.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(3600)))
                .user_agent("Falcon/1.0")
                .build()
                .into();
            let mut req = agent.get(&url);
            for (k, v) in &headers {
                if !k.eq_ignore_ascii_case("range") { req = req.header(k, v); }
            }
            if done > 0 {
                req = req.header("Range", format!("bytes={done}-"));
            }
            let mut resp = req.call().map_err(|e| e.to_string())?;
            let resumed = resp.status().as_u16() == 206;
            let total = resp
                .headers()
                .get("content-length")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .map(|len| if resumed { len + done } else { len })
                .unwrap_or(0);
            {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(d) = s.downloads.get_mut(idx) {
                    d.total = total;
                    if !resumed {
                        d.done = 0;
                    }
                }
            }
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .append(resumed)
                .truncate(!resumed)
                .open(&path)
                .map_err(|e| e.to_string())?;
            let mut reader = resp.body_mut().as_reader();
            let mut buf = [0u8; 65536];
            loop {
                if !flag.load(Ordering::Relaxed) {
                    return Ok(()); // paused; resume continues from file size
                }
                let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(d) = s.downloads.get_mut(idx) {
                    d.done += n as u64;
                }
            }
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = s.downloads.get_mut(idx) {
                d.finished = d.total == 0 || d.done >= d.total;
            }
            Ok(())
        })();
        {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(d) = s.downloads.get_mut(idx) {
                d.running = false;
                if let Ok(meta) = std::fs::metadata(&d.path.clone()) {
                    d.done = meta.len();
                }
            }
        }
        persist(&st2);
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            refresh_simple(&ui, &st3);
            match result {
                Ok(()) => toast(&ui, "حُفظ تقدم التنزيل"),
                Err(e) => ui.set_status(format!("التنزيل: {e}").into()),
            }
        });
    });
}

// ---------------- platform intents (Android) ----------------
#[cfg(target_os = "android")]
mod platform {
    use std::sync::Mutex;
    pub static VM: Mutex<Option<usize>> = Mutex::new(None);
    pub static ACTIVITY: Mutex<Option<usize>> = Mutex::new(None);

    pub fn with_env<F: FnOnce(&mut jni::JNIEnv, &jni::objects::JObject)>(f: F) {
        let vm_ptr = *VM.lock().unwrap_or_else(|e| e.into_inner());
        let act_ptr = *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(vm), Some(act)) = (vm_ptr, act_ptr) {
            unsafe {
                let Ok(vm) = jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) else { return };
                if let Ok(mut env) = vm.attach_current_thread() {
                    let activity = jni::objects::JObject::from_raw(act as jni::sys::jobject);
                    f(&mut env, &activity);
                    std::mem::forget(activity);
                };
            }
        }
    }

    /// Audio previews use the native engine, where the video-output path
    /// does not apply, so legacy_vo is always off here.
    pub fn play(url: &str, title: &str, audio: bool) { play_segments(url, title, audio, "", "", "", 0.0, false) }

    pub fn play_segments(url: &str, title: &str, audio: bool, segments: &str, headers: &str, subs: &str, start_secs: f64, legacy_vo: bool) {
        // JNI strings cannot hold NUL; strip it instead of unwrapping.
        let clean = |t: &str| t.replace('\0', "");
        let (url, title, segments, headers, subs) =
            (clean(url), clean(title), clean(segments), clean(headers), clean(subs));
        with_env(|env, activity| {
            let Ok(cls) = env.find_class("com/halhudhli/falcon/PlayerActivity") else { return };
            let Ok(intent_cls) = env.find_class("android/content/Intent") else { return };
            let Ok(intent) = env.new_object(&intent_cls, "(Landroid/content/Context;Ljava/lang/Class;)V", &[
                jni::objects::JValue::Object(activity),
                jni::objects::JValue::Object(&cls),
            ]) else { return };
            for (k, v) in [("url", url.as_str()), ("title", title.as_str()), ("segments", segments.as_str()), ("headers", headers.as_str()), ("subtitles", subs.as_str()), ("engine", if audio { "native" } else { "mpv" })] {
                let (Ok(jk), Ok(jv)) = (env.new_string(k), env.new_string(v)) else { return };
                let _ = env.call_method(&intent, "putExtra",
                    "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
                    &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Object(&jv)]);
            }
            if let Ok(jk) = env.new_string("audio") {
                let _ = env.call_method(&intent, "putExtra",
                    "(Ljava/lang/String;Z)Landroid/content/Intent;",
                    &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Bool(audio as u8)]);
            }
            // Settings toggle "legacy_vo" (default off): the player reads
            // this extra to pick the old video-output path.
            if let Ok(jk) = env.new_string("legacy_vo") {
                let _ = env.call_method(&intent, "putExtra",
                    "(Ljava/lang/String;Z)Landroid/content/Intent;",
                    &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Bool(legacy_vo as u8)]);
            }
            if let Ok(jk) = env.new_string("start") {
                let _ = env.call_method(&intent, "putExtra",
                    "(Ljava/lang/String;D)Landroid/content/Intent;",
                    &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Double(start_secs)]);
            }
            let _ = env.call_method(activity, "startActivity",
                "(Landroid/content/Intent;)V", &[jni::objects::JValue::Object(&intent)]);
        });
    }

    pub fn open_url(url: &str) {
        let url = url.replace('\0', "");
        with_env(|env, activity| {
            let Ok(uri_cls) = env.find_class("android/net/Uri") else { return };
            let Ok(jurl) = env.new_string(&url) else { return };
            let Ok(uri) = env.call_static_method(&uri_cls, "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[jni::objects::JValue::Object(&jurl)]).and_then(|v| v.l()) else { return };
            let Ok(intent_cls) = env.find_class("android/content/Intent") else { return };
            let Ok(action) = env.new_string("android.intent.action.VIEW") else { return };
            let Ok(intent) = env.new_object(&intent_cls,
                "(Ljava/lang/String;Landroid/net/Uri;)V",
                &[jni::objects::JValue::Object(&action), jni::objects::JValue::Object(&uri)])
                else { return };
            let _ = env.call_method(activity, "startActivity",
                "(Landroid/content/Intent;)V", &[jni::objects::JValue::Object(&intent)]);
        });
    }

    pub fn cast(url: &str, title: &str) {
        let (url, title) = (url.replace('\0', ""), title.replace('\0', ""));
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/CastClient") {
                if let (Ok(jurl), Ok(jtitle)) = (env.new_string(&url), env.new_string(&title)) {
                    let _ = env.call_static_method(&cls, "pickAndCast",
                        "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
                        &[jni::objects::JValue::Object(activity),
                          jni::objects::JValue::Object(&jurl),
                          jni::objects::JValue::Object(&jtitle)]);
                }
            }
        });
    }

    pub fn request_media() {
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/BugReport") {
                let _ = env.call_static_method(&cls, "requestMediaPermission",
                    "(Landroid/app/Activity;)V",
                    &[jni::objects::JValue::Object(activity)]);
            }
        });
    }

    pub fn share(text: &str) {
        let text = text.replace('\0', "");
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/BugReport") {
                if let Ok(jt) = env.new_string(&text) {
                    let _ = env.call_static_method(&cls, "shareText",
                        "(Landroid/app/Activity;Ljava/lang/String;)V",
                        &[jni::objects::JValue::Object(activity),
                          jni::objects::JValue::Object(&jt)]);
                }
            }
        });
    }

    pub fn bug_report() {
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/BugReport") {
                let _ = env.call_static_method(&cls, "captureAndShare",
                    "(Landroid/app/Activity;)V",
                    &[jni::objects::JValue::Object(activity)]);
            }
        });
    }

    /// SecureStore (Android Keystore AES/GCM). None on any failure; the
    /// caller must then refuse clear-text storage, never fall back.
    pub fn secure_encrypt(plain: &str) -> Option<String> { secure_call("encrypt", plain) }
    pub fn secure_decrypt(blob: &str) -> Option<String> { secure_call("decrypt", blob) }

    fn secure_call(method: &str, arg: &str) -> Option<String> {
        let arg = arg.replace('\0', "");
        let method = method.to_string();
        let mut out: Option<String> = None;
        with_env(|env, _activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/SecureStore") {
                if let Ok(jarg) = env.new_string(&arg) {
                    if let Ok(v) = env.call_static_method(&cls, &method,
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[jni::objects::JValue::Object(&jarg)]) {
                        if let Ok(obj) = v.l() {
                            if !obj.is_null() {
                                let js = jni::objects::JString::from(obj);
                                if let Ok(s) = env.get_string(&js) {
                                    out = Some(String::from(s));
                                };
                            }
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        });
        out.filter(|s| !s.is_empty())
    }

    /// "abnormal\n<arabic>" / "normal\n<arabic>" from ExitReasons, or
    /// None when the system has no record (pre-API-30 or first launch).
    pub fn last_exit() -> Option<String> {
        let mut out: Option<String> = None;
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/ExitReasons") {
                if let Ok(v) = env.call_static_method(&cls, "lastExit",
                    "(Landroid/content/Context;)Ljava/lang/String;",
                    &[jni::objects::JValue::Object(activity)]) {
                    if let Ok(obj) = v.l() {
                        if !obj.is_null() {
                            let js = jni::objects::JString::from(obj);
                            if let Ok(s) = env.get_string(&js) {
                                out = Some(String::from(s));
                            };
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        });
        out.filter(|s| !s.is_empty())
    }

    pub fn copy_text(text: &str) -> bool {
        let text = text.replace('\0', "");
        let mut done = false;
        with_env(|env, activity| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/ExitReasons") {
                if let Ok(jt) = env.new_string(&text) {
                    if let Ok(v) = env.call_static_method(&cls, "copyText",
                        "(Landroid/content/Context;Ljava/lang/String;)Z",
                        &[jni::objects::JValue::Object(activity),
                          jni::objects::JValue::Object(&jt)]) {
                        done = v.z().unwrap_or(false);
                    }
                }
            }
            let _ = env.exception_clear();
        });
        done
    }

    /// True only when a PlayerActivity instance actually received it.
    pub fn player_control(method: &str) -> bool {
        let method = method.to_string();
        let mut delivered = false;
        with_env(|env, _| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/PlayerActivity") {
                if let Ok(active) = env.call_static_method(&cls, "hasInstance", "()Z", &[])
                    .and_then(|v| v.z()) {
                    if active {
                        delivered = env.call_static_method(&cls, &method, "()V", &[]).is_ok();
                    }
                }
            }
        });
        delivered
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    pub fn play(_url: &str, _title: &str, _audio: bool) {}
    pub fn play_segments(_u: &str, _t: &str, _a: bool, _s: &str, _h: &str, _b: &str, _start: f64, _legacy_vo: bool) {}
    // No Android Keystore off-device: encryption honestly unavailable, so
    // persist refuses clear-text secrets there too.
    pub fn secure_encrypt(_plain: &str) -> Option<String> { None }
    pub fn secure_decrypt(_blob: &str) -> Option<String> { None }
    pub fn last_exit() -> Option<String> { None }
    pub fn copy_text(_text: &str) -> bool { false }
    pub fn open_url(_url: &str) {}
    pub fn player_control(_method: &str) -> bool { false }
    pub fn cast(_url: &str, _title: &str) {}
    pub fn share(_text: &str) {}
    pub fn bug_report() {}
    pub fn request_media() {}
}

fn open_player(ui: &AppWindow, st: &Shared, url: String, title: String, sub: String, audio: bool) {
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.player_url = url;
        s.player_segments = String::new();
        s.player_headers = String::new();
        s.player_subs = String::new();
        s.player_start = 0.0;
        s.player_title = title.clone();
        s.player_audio = audio;
        s.player_playing = false;
        s.player_pos = 0.0;
    }
    ui.set_player_title(title.into());
    ui.set_player_sub(sub.into());
    ui.set_player_playing(false);
    ui.set_player_progress(0.0);
    ui.set_player_time("يُفتح المشغّل الأصلي بملء الشاشة عند لمس التشغيل".into());
    ui.set_page(12);
}

fn scan_files_async(st: &Shared, weak: slint::Weak<AppWindow>) {
    platform::request_media();
    let st2 = st.clone();
    std::thread::spawn(move || {
        let n = scan_files(&st2);
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            refresh_simple(&ui, &st3);
            ui.set_status(if n == 0 {
                "لم تُوجد ملفات وسائط في المجلدات العامة — تُمنح صلاحية الوسائط عند طلب النظام، وتظهر تنزيلات Falcon هنا دائمًا.".into()
            } else { format!("وُجد {n} ملف وسائط") }.into());
        });
    });
}

fn scan_files(st: &Shared) -> usize {
    let roots = [
        "/storage/emulated/0/Movies",
        "/storage/emulated/0/Download",
        "/storage/emulated/0/DCIM",
    ];
    let exts = ["mp4", "mkv", "avi", "mov", "webm", "m4v", "mp3", "flac", "m4a"];
    let mut found = Vec::new();
    let mut stack: Vec<std::path::PathBuf> = roots.iter().map(Into::into).collect();
    // app downloads dir always readable
    stack.push(data_dir().join("downloads"));
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() && found.len() < 300 {
                stack.push(p);
            } else if let Some(ext) = p.extension().and_then(|x| x.to_str()) {
                if exts.contains(&ext.to_lowercase().as_str()) {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    found.push((
                        p.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                        p.to_string_lossy().into_owned(),
                        size,
                    ));
                }
            }
        }
        if found.len() >= 300 {
            break;
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found.dedup_by(|a, b| a.1 == b.1);
    let n = found.len();
    st.lock().unwrap_or_else(|e| e.into_inner()).files = found;
    n
}

const PROFILES: &[&str] = &["Zoro"];

/// Opening a title always starts clean: no stale sources/subtitles/OST,
/// season/episode reset, in-flight source replies invalidated, and the
/// history entry is persisted immediately.
fn open_title_state(st: &Shared, id: i32) {
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.selected = id;
        s.season = 1;
        s.episode = 1;
        s.sources.clear();
        s.subtitles.clear();
        s.ost.clear();
        s.current_video_id.clear();
        s.gen_sources += 1;
        s.history.retain(|x| *x != id);
        s.history.push(id);
    }
    persist(st);
}

fn run_app() {
    log_stage("run_app: creating window");
    let ui = match AppWindow::new() {
        Ok(ui) => ui,
        Err(e) => {
            log_stage(&format!("AppWindow::new failed: {e:?}"));
            return;
        }
    };
    log_stage("window created");
    register_arabic_fonts();
    let st: Shared = Arc::new(Mutex::new(State {
        catalogue: Vec::new(),
        catalogue_source: "لا كتالوج بعد — يُسجَّل الدخول إلى Nuvio أو يُضاف مفتاح TMDB".into(),
        country: "السعودية".into(),
        hero: 0,
        selected: 0,
        episode: 1,
        season: 1,
        started: Some(Instant::now()),
        ..Default::default()
    }));
    restore(&st);
    // Why the previous process ended (API 30+). An abnormal exit opens
    // the diagnostics page (26) first thing after the splash, below.
    if let Some(raw) = platform::last_exit() {
        if let Some((flag, text)) = raw.split_once('\n') {
            let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
            s.last_exit = text.to_string();
            s.last_exit_abnormal = flag == "abnormal";
            log_stage(&format!("last exit abnormal={}", s.last_exit_abnormal));
        }
    }
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        let diag = build_diag(&s);
        s.diag = diag;
        ui.set_identity(s.identity);
        log_stage(&format!("identity active: {}", s.identity));
        ui.set_profiles(model(PROFILES.iter().map(|p| slint::SharedString::from(*p)).collect::<Vec<_>>()));
        // All keys are in-app only now; fields show what is stored
        // (masked in the UI), blank means none, clearing erases on save.
        ui.set_key_tmdb(s.keys.get("tmdb").cloned().unwrap_or_default().into());
        ui.set_key_gemini(s.keys.get("gemini").cloned().unwrap_or_default().into());
        ui.set_key_simkl(s.keys.get("simkl").cloned().unwrap_or_default().into());
        ui.set_key_mdblist(s.keys.get("mdblist").cloned().unwrap_or_default().into());
        ui.set_key_youtube(s.keys.get("youtube").cloned().unwrap_or_default().into());
        ui.set_epg_url(s.keys.get("epg").cloned().unwrap_or_default().into());
    }
    refresh_home(&ui, &st);
    refresh_simple(&ui, &st);
    refresh_selected(&ui, &st);
    if !effective_key(&st.lock().unwrap_or_else(|e| e.into_inner()), "tmdb").is_empty() {
        fetch_tmdb(&st, ui.as_weak());
    }
    if !st.lock().unwrap_or_else(|e| e.into_inner()).addons.is_empty() {
        fetch_addon_catalogue(&st, ui.as_weak());
    }

    // splash -> login (or profiles if a Nuvio session is stored)
    let splash = Timer::default();
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        splash.start(TimerMode::SingleShot, Duration::from_millis(1600), move || {
            if let Some(ui) = weak.upgrade() {
                let (has_session, abnormal, secure_note) = {
                    let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                    (s.nuvio.is_some(), s.last_exit_abnormal, s.secure_note.clone())
                };
                if abnormal {
                    // Diagnostics first: reason, copy and share live there.
                    ui.set_page(26);
                    refresh_simple(&ui, &st2);
                    ui.set_status("آخر إغلاق كان غير طبيعي — سبب الإغلاق ظاهر في التشخيص ويُنسخ أو يُشارك من هناك".into());
                } else {
                    ui.set_page(if has_session { 2 } else { 1 });
                    if !secure_note.is_empty() {
                        ui.set_status(secure_note.into());
                    } else if has_session {
                        ui.set_status("جلسة Nuvio محفوظة — يُختار الملف الشخصي".into());
                    }
                }
            }
        });
    }

    // player position + downloads refresh ticker
    let ticker = Timer::default();
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ticker.start(TimerMode::Repeated, Duration::from_millis(700), move || {
            let Some(ui) = weak.upgrade() else { return };
            let page = ui.get_page();
            if page == 12 {
                let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                ui.set_player_time(if s.player_playing {
                    "يُشغَّل الآن — الموضع والتحكم الكامل في المشغّل بملء الشاشة".into()
                } else {
                    "يُفتح المشغّل الأصلي بملء الشاشة عند لمس التشغيل".into()
                });
            }
            if page == 18 {
                refresh_simple(&ui, &st2);
            }
        });
    }

    // navigation
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_nav(move |page| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_page(page);
            ui.set_status("".into());
            match page {
                4 => refresh_home(&ui, &st2),
                5 => refresh_grid(&ui, &st2, "movie", "الأفلام"),
                6 => refresh_grid(&ui, &st2, "series", "المسلسلات"),
                13 => {
                    if st2.lock().unwrap_or_else(|e| e.into_inner()).channels.is_empty() {
                        ui.set_busy(true);
                        fetch_channels(&st2, ui.as_weak(), "السعودية");
                    } else {
                        refresh_channels(&ui, &st2);
                    }
                    let sport_stale = {
                        let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        s.matches.is_empty()
                            || s.sport_at.is_none_or(|t| t.elapsed() > Duration::from_secs(300))
                    };
                    if sport_stale {
                        fetch_sports(&st2, ui.as_weak(), "كرة القدم");
                    }
                }
                14 => {
                    if st2.lock().unwrap_or_else(|e| e.into_inner()).matches.is_empty() {
                        ui.set_busy(true);
                        fetch_sports(&st2, ui.as_weak(), "كرة القدم");
                    }
                }
                15 => {
                    if st2.lock().unwrap_or_else(|e| e.into_inner()).tracks.is_empty() {
                        ui.set_busy(true);
                        fetch_music(&st2, ui.as_weak(), None);
                    }
                }
                17 => {
                    ui.set_busy(true);
                    scan_files_async(&st2, ui.as_weak());
                }
                21 | 19 | 20 | 18 | 25 => refresh_simple(&ui, &st2),
                26 => {
                    let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                    let diag = build_diag(&s);
                    s.diag = diag;
                    drop(s);
                    refresh_simple(&ui, &st2);
                }
                _ => {}
            }
        });
    }

    // focus / open (first tap focus, second tap open — handled in Slint)
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_focus_item(move |id| {
            let Some(ui) = weak.upgrade() else { return };
            ui.set_focused_id(id);
            st2.lock().unwrap_or_else(|e| e.into_inner()).hero = id;
            refresh_home(&ui, &st2);
        });
    }
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_open_item(move |id| {
            let Some(ui) = weak.upgrade() else { return };
            open_title_state(&st2, id);
            ui.set_busy(false);
            ui.set_chapter(0);
            refresh_selected(&ui, &st2);
            ui.set_page(9);
            // Real meta (episodes/cast/artwork) from the serving addon.
            let st3 = st2.clone();
            let weak2 = ui.as_weak();
            std::thread::spawn(move || {
                let (addons, title, tmdb_key) = {
                    let s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    (s.addon_infos.clone(), find_title(&s, id).cloned(),
                     effective_key(&s, "tmdb"))
                };
                if let Some(mut t) = title {
                    if !tmdb_key.is_empty() && t.tmdb_id > 0 {
                        net::tmdb_details(&tmdb_key, &mut t);
                        if t.content_id.is_empty() { t.content_id = t.imdb.clone(); }
                    }
                    if net::addon_meta(&addons, &mut t) {
                        {
                            let mut s = st3.lock().unwrap_or_else(|e| e.into_inner());
                            if s.selected != id { return; }
                            if let Some(slot) = s.catalogue.iter_mut().find(|x| x.id == id) {
                                let (progress, last_watched, resume_secs, resume_video_id) =
                                    (slot.progress, slot.last_watched, slot.resume_secs,
                                     slot.resume_video_id.clone());
                                *slot = t;
                                slot.progress = progress;
                                slot.last_watched = last_watched;
                                slot.resume_secs = resume_secs;
                                slot.resume_video_id = resume_video_id;
                            }
                        }
                        let st4 = st3.clone();
                        let weak3 = weak2.clone();
                        spawn_ui(weak2, move |ui| refresh_selected(&ui, &st4));
                        fetch_posters(&st3, weak3);
                    }
                }
            });
        });
    }

    // profiles + PIN
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_profile_pick(move |i| {
            let Some(ui) = weak.upgrade() else { return };
            {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                s.pin_profile = i as usize;
                s.pin_buffer.clear();
            }
            ui.set_pin_dots("".into());
            ui.set_page(3);
        });
    }
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_pin_digit(move |d| {
            let Some(ui) = weak.upgrade() else { return };
            let d = d.to_string();
            if d == "إلغاء" {
                ui.set_page(2);
                return;
            }
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if d == "⌫" {
                s.pin_buffer.pop();
            } else if s.pin_buffer.len() < 4 {
                s.pin_buffer.push_str(&d);
            }
            ui.set_pin_dots("● ".repeat(s.pin_buffer.len()).into());
            if s.pin_buffer.len() == 4 {
                let name = PROFILES[s.pin_profile.min(PROFILES.len() - 1)].to_string();
                let hash = format!("{:x}", s.pin_buffer.bytes().fold(0xcbf29ce484222325u64, |a, b| (a ^ b as u64).wrapping_mul(0x100000001b3)));
                match s.pins.get(&name) {
                    None => {
                        s.pins.insert(name.clone(), hash);
                        s.profile = name;
                        drop(s);
                        persist(&st2);
                        refresh_home(&ui, &st2);
                        refresh_simple(&ui, &st2);
                        ui.set_page(4);
                        toast(&ui, "حُفظ الرمز وفُتح الملف");
                    }
                    Some(stored) if *stored == hash => {
                        s.profile = name;
                        drop(s);
                        persist(&st2);
                        refresh_home(&ui, &st2);
                        refresh_simple(&ui, &st2);
                        ui.set_page(4);
                    }
                    Some(_) => {
                        s.pin_buffer.clear();
                        ui.set_pin_dots("".into());
                        toast(&ui, "رمز غير صحيح — يُعاد الإدخال");
                    }
                }
            }
        });
    }

    // settings toggles
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_toggle_setting(move |key, value| {
            let Some(ui) = weak.upgrade() else { return };
            st2.lock().unwrap_or_else(|e| e.into_inner()).toggles.insert(key.to_string(), value);
            persist(&st2);
            refresh_simple(&ui, &st2);
            if key.as_str() == "live_health" {
                refresh_channels(&ui, &st2);
            }
            if key.as_str() == "key_tmdb" && !value {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                s.catalogue.retain(|t| t.source != "TMDB");
                drop(s);
                refresh_home(&ui, &st2);
                ui.set_status("أُوقف TMDB — يبقى سحب إضافات Nuvio الفعلي وحده".into());
            }
        });
    }

    // search: addon catalogs first (actual pull), TMDB merges in
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_search_changed(move |q| {
            let Some(ui) = weak.upgrade() else { return };
            let q = q.to_string();
            if q.trim().len() < 2 {
                ui.set_busy(false);
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                s.gen_search += 1;
                ui.set_search_items(model(s.catalogue.iter().take(30)
                    .map(|t| to_item(&s, t)).collect()));
                ui.set_status(s.catalogue_source.clone().into());
                return;
            }
            ui.set_busy(true);
            let gen = {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                s.gen_search += 1;
                s.gen_search
            };
            let st3 = st2.clone();
            let weak2 = ui.as_weak();
            std::thread::spawn(move || {
                let (addons, key) = {
                    let s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    (s.addon_infos.clone(), effective_key(&s, "tmdb"))
                };
                let mut found = net::addon_search(&addons, &q);
                let n_addon = found.len();
                if !key.is_empty() {
                    if let Ok(tmdb) = net::tmdb_search(&key, &q) {
                        for t in tmdb {
                            if !found.iter().any(|x| x.tmdb_id == t.tmdb_id && x.kind == t.kind) {
                                found.push(t);
                            }
                        }
                    }
                }
                {
                    let mut s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    if s.gen_search != gen { return; } // stale reply
                    for t in &found {
                        if !s.catalogue.iter().any(|x| x.id == t.id) {
                            s.catalogue.push(t.clone());
                        }
                    }
                }
                bump(&st3, "search");
                let st4 = st3.clone();
                let weak3 = weak2.clone();
                spawn_ui(weak2, move |ui| {
                    ui.set_busy(false);
                    let s = st4.lock().unwrap_or_else(|e| e.into_inner());
                    ui.set_search_items(model(found.iter().map(|t| to_item(&s, t)).collect()));
                    ui.set_status(if found.is_empty() {
                        "لا نتائج — تُجرَّب كلمة أخرى، أو يُتحقق من دخول Nuvio ومفتاح TMDB".into()
                    } else {
                        format!("{} نتيجة ({} من إضافات Nuvio)", found.len(), n_addon).into()
                    });
                });
                fetch_posters(&st3, weak3);
            });
        });
    }

    // list line clicks
    {
        let weak = ui.as_weak();
        let st2 = st.clone();
        ui.on_line_clicked(move |page, id| {
            let Some(ui) = weak.upgrade() else { return };
            match page {
                10 => {
                    {
                        let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        s.season = ((id as u32) / 1000).max(1);
                        s.episode = ((id as u32) % 1000).max(1);
                    }
                    ui.set_chapter(1);
                    ui.set_busy(true);
                    fetch_sources(&st2, ui.as_weak());
                }
                11 => {
                    let (src, subs, title, resume) = {
                        let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        let t = find_title(&s, s.selected);
                        let resume = t.map(|t| {
                            if t.resume_video_id.is_empty()
                                || t.resume_video_id == s.current_video_id {
                                t.resume_secs
                            } else { 0.0 }
                        }).unwrap_or(0.0);
                        (s.sources.get(id as usize).cloned(),
                         s.subtitles.clone(),
                         t.map(|t| t.name.clone()).unwrap_or_default(),
                         resume)
                    };
                    if let Some(src) = src {
                        let headers = src.headers.iter()
                            .map(|(k, v)| format!("{k}: {v}"))
                            .collect::<Vec<_>>().join("\n");
                        // subtitles already sorted Arabic-first in net.rs
                        let sub_urls = subs.iter().map(|(u, _, _)| u.clone())
                            .collect::<Vec<_>>().join("\n");
                        open_player(&ui, &st2, src.url, title,
                            format!("{} · {}", src.name, src.title), false);
                        let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        s.player_headers = headers;
                        s.player_subs = sub_urls;
                        s.player_start = resume;
                    }
                }
                13 => {
                    let ch = st2.lock().unwrap_or_else(|e| e.into_inner()).channels.get(id as usize).cloned();
                    if let Some(ch) = ch {
                        let headers = ch.headers.iter()
                            .map(|(k, v)| format!("{k}: {v}"))
                            .collect::<Vec<_>>().join("\n");
                        open_player(&ui, &st2, ch.url, ch.name.clone(),
                            format!("بث مباشر · {}", ch.group), false);
                        st2.lock().unwrap_or_else(|e| e.into_inner()).player_headers = headers;
                    }
                }
                14 => {
                    ui.set_page(13);
                    if st2.lock().unwrap_or_else(|e| e.into_inner()).channels.is_empty() {
                        ui.set_busy(true);
                        fetch_channels(&st2, ui.as_weak(), "السعودية");
                    }
                    toast(&ui, "تُختار قناة رياضية من البث المباشر للمشاهدة");
                }
                15 => {
                    let track = st2.lock().unwrap_or_else(|e| e.into_inner()).tracks.get(id as usize).cloned();
                    if let Some(t) = track {
                        if t.preview.is_empty() {
                            toast(&ui, "لا معاينة صوتية لهذه الأغنية");
                        } else {
                            {
                                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                                s.music_title = format!("{} — {}", t.title, t.artist);
                                s.music_url = t.preview.clone();
                                s.music_playing = true;
                            }
                            refresh_simple(&ui, &st2);
                            platform::play(&t.preview, &format!("{} — {}", t.title, t.artist), true);
                        }
                    }
                }
                16 => {
                    let item = st2.lock().unwrap_or_else(|e| e.into_inner()).yt.get(id as usize).cloned();
                    if let Some((title, channel, vid)) = item {
                        if !key_on(&st2.lock().unwrap_or_else(|e| e.into_inner()), "youtube") {
                            toast(&ui, "يوتيوب متوقف من زر تشغيله في الإعدادات");
                        } else {
                            ui.set_busy(true);
                            toast(&ui, "يُستخرج البث بلا إعلانات…");
                            let st3 = st2.clone();
                            let weak = ui.as_weak();
                            std::thread::spawn(move || {
                                let segs = net::sponsor_segments(&vid);
                                let seg_str = segs.iter()
                                    .map(|(a, b)| format!("{a:.1}-{b:.1}"))
                                    .collect::<Vec<_>>().join(",");
                                match net::youtube_hls(&vid) {
                                    Ok(hls) => spawn_ui(weak, move |ui| {
                                        ui.set_busy(false);
                                        open_player(&ui, &st3, hls, title,
                                            format!("يوتيوب بلا إعلانات · {channel}"), false);
                                        st3.lock().unwrap_or_else(|e| e.into_inner())
                                            .player_segments = seg_str;
                                    }),
                                    Err(e) => spawn_ui(weak, move |ui| {
                                        ui.set_busy(false);
                                        ui.set_status(format!("يوتيوب: {e}").into());
                                    }),
                                }
                            });
                        }
                    }
                }
                31 => {
                    let row = st2.lock().unwrap_or_else(|e| e.into_inner())
                        .ost.get(id as usize).cloned();
                    if let Some((label, sub, url, audio)) = row {
                        if let Some(q) = url.strip_prefix("ytq:") {
                            // soundtrack song -> ad-free YouTube playback
                            let (_key, on) = {
                                let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                                (s.keys.get("youtube").cloned().unwrap_or_default(),
                                 key_on(&s, "youtube"))
                            };
                            if !on {
                                toast(&ui, "يوتيوب متوقف من زر تشغيله في الإعدادات");
                            } else {
                                ui.set_busy(true);
                                toast(&ui, "يُبحث ويُستخرج البث بلا إعلانات…");
                                let q = q.to_string();
                                let st3 = st2.clone();
                                let weak = ui.as_weak();
                                std::thread::spawn(move || {
                                    let found = net::youtube_search(&q)
                                        .ok().and_then(|v| v.into_iter()
                                            .find(|(t, _, _)| yt_title_matches(&label, t)));
                                    match found {
                                        Some((t, ch, vid)) => {
                                            let segs = net::sponsor_segments(&vid);
                                            let seg_str = segs.iter()
                                                .map(|(a, b)| format!("{a:.1}-{b:.1}"))
                                                .collect::<Vec<_>>().join(",");
                                            match net::youtube_hls(&vid) {
                                                Ok(hls) => spawn_ui(weak, move |ui| {
                                                    ui.set_busy(false);
                                                    open_player(&ui, &st3, hls, t,
                                                        format!("ساوند تراك بلا إعلانات · {ch}"), false);
                                                    st3.lock().unwrap_or_else(|e| e.into_inner())
                                                        .player_segments = seg_str;
                                                }),
                                                Err(e) => spawn_ui(weak, move |ui| {
                                                    ui.set_busy(false);
                                                    ui.set_status(format!("يوتيوب: {e}").into());
                                                }),
                                            }
                                        }
                                        None => spawn_ui(weak, move |ui| {
                                            ui.set_busy(false);
                                            ui.set_status("لا نتيجة يوتيوب تطابق اسم هذه الأغنية".into());
                                        }),
                                    }
                                });
                            }
                        } else {
                            open_player(&ui, &st2, url, label, sub, audio);
                        }
                    }
                }
                17 => {
                    let f = st2.lock().unwrap_or_else(|e| e.into_inner()).files.get(id as usize).cloned();
                    if let Some((name, path, _)) = f {
                        let audio = path.ends_with(".mp3") || path.ends_with(".flac") || path.ends_with(".m4a");
                        open_player(&ui, &st2, format!("file://{path}"), name, "ملف محلي".into(), audio);
                    }
                }
                18 => {
                    let (running, finished, path, name) = {
                        let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        match s.downloads.get(id as usize) {
                            Some(d) => (d.running, d.finished, d.path.clone(), d.name.clone()),
                            None => return,
                        }
                    };
                    if finished {
                        open_player(&ui, &st2, format!("file://{path}"), name, "تنزيل مكتمل".into(), false);
                    } else if running {
                        if let Some(flag) = st2.lock().unwrap_or_else(|e| e.into_inner()).dl_flags.get(&(id as usize)) {
                            flag.store(false, Ordering::Relaxed);
                        }
                        toast(&ui, "أُوقف التنزيل مؤقتًا — يُستأنف من حيث توقف");
                    } else {
                        start_download(&st2, ui.as_weak(), id as usize);
                        toast(&ui, "استُؤنف التنزيل");
                    }
                    refresh_simple(&ui, &st2);
                }
                19 | 20 => {
                    open_title_state(&st2, id);
                    ui.set_busy(false);
                    ui.set_chapter(0);
                    refresh_selected(&ui, &st2);
                    ui.set_page(9);
                }
                22 => {
                    let actor = {
                        let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                        find_title(&s, s.selected)
                            .and_then(|t| t.cast.get(id as usize).cloned())
                    };
                    if let Some((name, role)) = actor {
                        ui.set_actor_name(name.into());
                        ui.set_actor_sub(format!("بدور {role} — تُعرض الأعمال من الكتالوج الحالي، وتُوسَّع بمفتاح TMDB المضاف من الإعدادات.").into());
                        ui.set_page(22);
                    }
                }
                _ => {}
            }
        });
    }

    register_actions(&ui, &st);
    log_stage("entering event loop");
    match ui.run() {
        Ok(()) => log_stage("event loop exited cleanly"),
        Err(e) => log_stage(&format!("ui.run failed: {e:?}")),
    }
    drop(splash);
    drop(ticker);
}

/// Page-12 controls must not claim success without a live player.
fn control_or_toast(ui: &AppWindow, method: &str, ok_msg: &str) -> bool {
    if platform::player_control(method) {
        if !ok_msg.is_empty() { toast(ui, ok_msg); }
        true
    } else {
        toast(ui, "لا مشغّل نشط حاليًا — يُفتح التشغيل بملء الشاشة أولًا");
        false
    }
}

/// XMLTV timestamp "20261215220000 +0300" -> unix seconds.
fn xmltv_epoch(t: &str) -> Option<i64> {
    let digits: String = t.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.len() < 14 { return None; }
    let num = |a: usize, b: usize| digits[a..b].parse::<i64>().ok();
    let (y, mo, d, h, mi, sec) = (num(0,4)?, num(4,6)?, num(6,8)?,
                                  num(8,10)?, num(10,12)?, num(12,14)?);
    let days = {
        let y = if mo <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (mo + 9) % 12;
        era * 146097 + yoe * 365 + yoe / 4 - yoe / 100
            + (153 * mp + 2) / 5 + d - 1 - 719468
    };
    let mut epoch = days * 86400 + h * 3600 + mi * 60 + sec;
    if let Some(tz) = t.split_whitespace().nth(1) {
        if tz.len() == 5 && tz.is_ascii() {
            let sign = if tz.starts_with('-') { -1 } else { 1 };
            let th: i64 = tz[1..3].parse().ok()?;
            let tm: i64 = tz[3..5].parse().ok()?;
            epoch -= sign * (th * 3600 + tm * 60);
        }
    }
    Some(epoch)
}

fn register_actions(ui: &AppWindow, st: &Shared) {
    let weak = ui.as_weak();
    let st = st.clone();
    ui.on_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let a = action.to_string();
        let (cmd, arg) = match a.split_once(':') {
            Some((c, rest)) => (c.to_string(), rest.to_string()),
            None => (a.clone(), String::new()),
        };
        match cmd.as_str() {
            "identity" => {
                let id: i32 = arg.parse().unwrap_or(0);
                let id = id.clamp(0, 4);
                st.lock().unwrap_or_else(|e| e.into_inner()).identity = id;
                persist(&st);
                ui.set_identity(id);
                let name = ["المِجثم والديوان", "الانقضاض", "البرقع", "سماء مقلوبة", "خيوط مشدودة"][id as usize];
                log_stage(&format!("identity active: {id}"));
                toast(&ui, &format!("طُبّقت هوية «{name}» على كل الصفحات وحُفظت"));
            }
            "guest" => {
                // No demo data: guest sees live TV, sports and YouTube for
                // real, and an honest empty catalogue until login/TMDB.
                st.lock().unwrap_or_else(|e| e.into_inner()).profile = "Zoro".into();
                refresh_home(&ui, &st);
                ui.set_status("دون حساب: المباشر والرياضة ويوتيوب فعلية، والكتالوج ينتظر دخول Nuvio أو مفتاح TMDB".into());
                ui.set_page(4);
            }
            "login" => {
                let email = ui.get_login_email().to_string();
                let pass = ui.get_login_pass().to_string();
                if email.trim().is_empty() || pass.is_empty() {
                    ui.set_status("يُدخل البريد وكلمة المرور، أو تُستخدم المتابعة دون حساب للمباشر ويوتيوب".into());
                    return;
                }
                ui.set_busy(true);
                ui.set_status("يُسجَّل الدخول إلى Nuvio وتُسحب الإضافات…".into());
                let st2 = st.clone();
                let weak2 = ui.as_weak();
                std::thread::spawn(move || match net::nuvio_login(email.trim(), &pass) {
                    Ok(session) => {
                        let addons_result = net::nuvio_addons(&session);
                        {
                            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            s.nuvio = Some(session);
                            if let Ok(addons) = &addons_result {
                                s.addons = addons.clone();
                            }
                        }
                        persist(&st2);
                        bump(&st2, "nuvio");
                        match addons_result {
                            Ok(addons) => {
                                let n = addons.len();
                                let st4 = st2.clone();
                                let weak3 = weak2.clone();
                                spawn_ui(weak2, move |ui| {
                                    ui.set_busy(true);
                                    ui.set_status(format!("سُجّل الدخول — تُسحب كتالوجات {n} إضافة فعليًا…").into());
                                    ui.set_page(2);
                                });
                                fetch_addon_catalogue(&st4, weak3);
                            }
                            Err(e) => spawn_ui(weak2, move |ui| {
                                ui.set_busy(false);
                                ui.set_page(2);
                                ui.set_status(format!(
                                    "سُجّل الدخول لكن تعذّر جلب إضافات الحساب: {e}").into());
                            }),
                        }
                    }
                    Err(e) => spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_status(e.into());
                    }),
                });
            }
            "logout" => {
                {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.nuvio = None;
                    s.addons.clear();
                    s.addon_infos.clear();
                    s.home_rows_data.clear();
                    s.catalogue.retain(|t| t.source == "TMDB");
                    s.catalogue_source = if s.catalogue.is_empty() {
                        "لا كتالوج بعد — يُسجَّل الدخول إلى Nuvio أو يُضاف مفتاح TMDB".into()
                    } else { "كتالوج TMDB بالعربية أولًا".into() };
                }
                persist(&st);
                ui.set_page(1);
                toast(&ui, "سُجّل الخروج من Nuvio");
            }
            "hero-open" | "hero-play" | "hero-list" => {
                let id = st.lock().unwrap_or_else(|e| e.into_inner()).hero;
                if id == 0 {
                    ui.set_page(1);
                    toast(&ui, "يُسجَّل الدخول إلى Nuvio أولًا لتُسحب الإضافات فعليًا");
                    return;
                }
                if cmd != "hero-list" { open_title_state(&st, id); }
                else { st.lock().unwrap_or_else(|e| e.into_inner()).selected = id; }
                if cmd == "hero-list" {
                    toggle_library(&ui, &st, id);
                } else {
                    ui.set_chapter(if cmd == "hero-play" { 1 } else { 0 });
                    refresh_selected(&ui, &st);
                    ui.set_page(9);
                    if cmd == "hero-play" {
                        ui.set_busy(true);
                        fetch_sources(&st, ui.as_weak());
                    }
                }
            }
            "sel-play" => {
                ui.set_chapter(1);
                ui.set_busy(true);
                fetch_sources(&st, ui.as_weak());
            }
            "sel-list" => {
                let id = st.lock().unwrap_or_else(|e| e.into_inner()).selected;
                toggle_library(&ui, &st, id);
                refresh_selected(&ui, &st);
            }
            "sel-download" => {
                let src = st.lock().unwrap_or_else(|e| e.into_inner()).sources.first().cloned();
                match src {
                    Some(src) => add_download(&ui, &st, src.url, src.headers),
                    None => {
                        ui.set_chapter(1);
                        ui.set_busy(true);
                        fetch_sources(&st, ui.as_weak());
                        toast(&ui, "تُجلب المصادر أولًا، ثم يُنزَّل المختار");
                    }
                }
            }
            "sel-share" => {
                let name = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    find_title(&s, s.selected).map(|t| t.name.clone()).unwrap_or_default()
                };
                platform::share(&format!("Falcon — {name}"));
            }
            "trailer" => {
                let (name, _key, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (find_title(&s, s.selected).map(|t| {
                        if t.original.is_empty() { t.name.clone() } else { t.original.clone() }
                    }).unwrap_or_default(),
                     s.keys.get("youtube").cloned().unwrap_or_default(), key_on(&s, "youtube"))
                };
                if !on {
                    ui.set_status("يوتيوب متوقف من زر تشغيله في الإعدادات".into());
                } else {
                    ui.set_busy(true);
                    let st2 = st.clone();
                    let weak2 = ui.as_weak();
                    std::thread::spawn(move || {
                        let found = net::youtube_search(&format!("{name} trailer"))
                            .ok().and_then(|v| v.into_iter()
                                .find(|(t, _, _)| yt_title_matches(&name, t)));
                        match found {
                            Some((t, ch, vid)) => match net::youtube_hls(&vid) {
                                Ok(hls) => spawn_ui(weak2, move |ui| {
                                    ui.set_busy(false);
                                    open_player(&ui, &st2, hls, t,
                                        format!("مقطع بلا إعلانات · {ch}"), false);
                                }),
                                Err(e) => spawn_ui(weak2, move |ui| {
                                    ui.set_busy(false);
                                    ui.set_status(format!("يوتيوب: {e}").into());
                                }),
                            },
                            None => spawn_ui(weak2, move |ui| {
                                ui.set_busy(false);
                                ui.set_status("لا مقطع يوتيوب يطابق اسم هذا العمل".into());
                            }),
                        }
                    });
                }
            }
            "similar" => {
                ui.set_page(8);
                let genres = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    find_title(&s, s.selected).map(|t| t.genres.clone()).unwrap_or_default()
                };
                let first = genre_tokens(&genres).into_iter().next().unwrap_or_default();
                ui.set_search_text(first.clone().into());
                ui.invoke_search_changed(first.into());
            }
            "genre" => {
                let page = ui.get_page();
                let kind = match page {
                    5 => "movie",
                    6 => "series",
                    _ => "anime",
                };
                let s = st.lock().unwrap_or_else(|e| e.into_inner());
                ui.set_grid_items(model(
                    s.catalogue
                        .iter()
                        .filter(|t| t.kind == kind && (arg == "الكل" || genre_match(&t.genres, &arg)))
                        .map(|t| to_item(&s, t))
                        .collect(),
                ));
            }
            "chapter" => {
                if arg == "1" {
                    ui.set_busy(true);
                    fetch_sources(&st, ui.as_weak());
                } else if arg == "9" {
                    // work music: OP/ED for anime, soundtrack otherwise
                    let (name, year, kind) = {
                        let s = st.lock().unwrap_or_else(|e| e.into_inner());
                        s.catalogue.iter().find(|x| x.id == s.selected)
                            .map(|x| (if x.original.is_empty() { x.name.clone() } else { x.original.clone() }, x.year, x.kind))
                            .unwrap_or_default()
                    };
                    ui.set_busy(true);
                    ui.set_status(if kind == "anime" {
                        "تُجلب الأوپنينق والإندينق من AnimeThemes…".into()
                    } else {
                        "يُجلب الساوند تراك…".into()
                    });
                    let st2 = st.clone();
                    let weak2 = ui.as_weak();
                    std::thread::spawn(move || {
                        let r = if kind == "anime" {
                            net::anime_themes(&name, year)
                        } else {
                            net::soundtrack(&name, year)
                        };
                        match r {
                            Ok(rows) => {
                                st2.lock().unwrap_or_else(|e| e.into_inner()).ost = rows;
                                let st3 = st2.clone();
                                spawn_ui(weak2, move |ui| {
                                    ui.set_busy(false);
                                    ui.set_status("".into());
                                    refresh_simple(&ui, &st3);
                                });
                            }
                            Err(e) => spawn_ui(weak2, move |ui| {
                                ui.set_busy(false);
                                // no trusted match: hide the music section
                                ui.set_chapters(model(
                                    ["الحلقات","المصادر","لماذا قد يعجب","القصة","الطاقم","الشركات","الوسائط","التفاصيل","مقترحات"]
                                        .iter().map(|c| slint::SharedString::from(*c)).collect::<Vec<_>>()));
                                ui.set_chapter(0);
                                ui.set_status(format!("موسيقى العمل: {e}").into());
                            }),
                        }
                    });
                }
            }
            "refresh-sources" => {
                ui.set_busy(true);
                fetch_sources(&st, ui.as_weak());
            }
            "play-external" => {
                let (url, title, audio, segments, headers, subs, start, legacy_vo) = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.player_playing = true;
                    let legacy_vo = toggle_on(&s, "legacy_vo");
                    (s.player_url.clone(), s.player_title.clone(), s.player_audio, s.player_segments.clone(), s.player_headers.clone(), s.player_subs.clone(), s.player_start, legacy_vo)
                };
                ui.set_player_playing(true);
                if url.is_empty() {
                    toast(&ui, "لا مصدر محدد بعد");
                } else {
                    platform::play_segments(&url, &title, audio, &segments, &headers, &subs, start, legacy_vo);
                }
            }
            "cast" => {
                let (url, title) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (s.player_url.clone(), s.player_title.clone())
                };
                if url.starts_with("http") {
                    platform::cast(&url, &title);
                } else {
                    toast(&ui, "البث إلى Chromecast يحتاج مصدرًا عبر الشبكة");
                }
            }
            "player-toggle" => {
                let playing = !st.lock().unwrap_or_else(|e| e.into_inner()).player_playing;
                if control_or_toast(&ui,
                    if playing { "resumePlayback" } else { "pausePlayback" }, "") {
                    st.lock().unwrap_or_else(|e| e.into_inner()).player_playing = playing;
                    ui.set_player_playing(playing);
                }
            }
            "seek-back" | "seek-fwd" => {
                control_or_toast(&ui,
                    if cmd == "seek-fwd" { "seekForward" } else { "seekBack" },
                    if cmd == "seek-fwd" { "قُدّم ١٠ ثوانٍ" } else { "رُجع ١٠ ثوانٍ" });
            }
            "sub-size" => { control_or_toast(&ui, "cycleSubtitleSize", ""); }
            "sub-delay" => { control_or_toast(&ui, "cycleSubtitleDelay", ""); }
            "sub-bg" => { control_or_toast(&ui, "cycleSubtitleBackground", ""); }
            "yt-title" => {
                let name = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.catalogue.iter().find(|x| x.id == s.selected)
                        .map(|x| x.name.clone()).unwrap_or_default()
                };
                ui.set_search_text(name.into());
                ui.set_page(16);
                ui.set_status("يُبحث عن مقاطع هذا العمل في يوتيوب بلا إعلانات".into());
            }
            "subtitles" => { control_or_toast(&ui, "cycleSubtitle", "بُدّلت الترجمة في المشغّل"); }
            "audio" => { control_or_toast(&ui, "cycleAudio", "بُدّل المسار الصوتي في المشغّل"); }
            "speed" => { control_or_toast(&ui, "cycleSpeed", "بُدّلت سرعة التشغيل في المشغّل"); }
            "sleep" => { control_or_toast(&ui, "cycleSleepTimer", "مؤقّت النوم: ٤٥ دقيقة، ولمسة أخرى تلغيه"); }
            "skip-intro" => {
                let on = toggle_on(&st.lock().unwrap_or_else(|e| e.into_inner()), "skip_intro");
                if on {
                    control_or_toast(&ui, "skipIntro", "تُخطيت المقدمة");
                } else {
                    toast(&ui, "تخطي المقدمات متوقف في الإعدادات");
                }
            }
            "season" => {
                let n: u32 = arg.parse().unwrap_or(1);
                st.lock().unwrap_or_else(|e| e.into_inner()).season = n.max(1);
                toast(&ui, &format!("الموسم {n} — تُجلب مصادر حلقاته عند المشاهدة"));
            }
            "next-ep" => {
                let next = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    let max_ep = find_title(&s, s.selected).map(|t| t.episodes.len() as u32).unwrap_or(0);
                    if max_ep == 0 {
                        toast(&ui, "لا حلقات لهذا العمل");
                        return;
                    }
                    if s.episode >= max_ep {
                        toast(&ui, "هذه آخر حلقة معروفة");
                        return;
                    }
                    s.episode += 1;
                    s.episode
                };
                toast(&ui, &format!("الحلقة {next} — تُجلب مصادرها"));
                ui.set_page(9);
                ui.set_chapter(1);
                ui.set_busy(true);
                fetch_sources(&st, ui.as_weak());
            }
            "player-download" => {
                let (url, headers) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    let headers = s.player_headers.lines().filter_map(|l| {
                        l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    }).collect();
                    (s.player_url.clone(), headers)
                };
                if url.starts_with("http") {
                    add_download(&ui, &st, url, headers);
                } else {
                    toast(&ui, "هذا المصدر محلي أو بث مباشر لا يُنزَّل");
                }
            }
            "companion-ask" | "companion-search" => {
                let question = if cmd == "companion-search" {
                    ui.get_search_text().to_string()
                } else {
                    ui.get_companion_text().to_string()
                };
                if question.trim().is_empty() {
                    ui.set_status(if cmd == "companion-search" {
                        "يُكتب وصف العمل المطلوب أولًا"
                    } else {
                        "يُكتب السؤال أولًا"
                    }.into());
                    return;
                }
                let (key, enabled) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (effective_key(&s, "gemini"), key_on(&s, "gemini"))
                };
                if key.is_empty() {
                    ui.set_status("مساعد Falcon يحتاج مفتاح Gemini — يُدخل في الإعدادات فيُفعَّل فورًا".into());
                    if cmd == "companion-search" {
                        ui.set_page(25);
                    }
                    return;
                }
                if !enabled {
                    ui.set_status("مساعد Falcon متوقف من زر تشغيل Gemini في الإعدادات".into());
                    return;
                }
                let q = if cmd == "companion-search" {
                    format!("اقترح أعمالًا تناسب هذا الوصف، بالعربية وباختصار: {question}")
                } else {
                    // On the title/player pages the assistant knows the current
                    // work and answers in its context, like Mawj's companion.
                    let ctx = {
                        let s = st.lock().unwrap_or_else(|e| e.into_inner());
                        find_title(&s, s.selected).map(|t| {
                            format!("العمل الحالي: {} ({})، الأنواع: {}، التقييم: {:.1}. القصة: {}", t.name, t.year, t.genres, t.rating, t.story)
                        }).unwrap_or_default()
                    };
                    let page = ui.get_page();
                    if (page == 9 || page == 12) && !ctx.is_empty() {
                        format!("أنت مساعد Falcon. {ctx}\nأجب عن سؤال المستخدم عن هذا العمل تحديدًا، بالعربية الفصحى وباختصار ودون حرق للأحداث: {}", question)
                    } else {
                        format!("أجب بالعربية الفصحى وباختصار دون حرق للأحداث: {}", question)
                    }
                };
                ui.set_busy(true);
                let weak2 = ui.as_weak();
                std::thread::spawn(move || {
                    let r = net::gemini_ask(&key, &q);
                    spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_status(match r {
                            Ok(t) => t.into(),
                            Err(e) => format!("مساعد Falcon: {e}").into(),
                        });
                    });
                });
            }
            "mood" => {
                let s = st.lock().unwrap_or_else(|e| e.into_inner());
                let mut top: Vec<&Title> = s.catalogue.iter().collect();
                top.sort_by(|a, b| b.rating.partial_cmp(&a.rating).unwrap_or(std::cmp::Ordering::Equal));
                ui.set_search_items(model(top.iter().take(10).map(|t| to_item(&s, t)).collect()));
                ui.set_status("مزاج الليلة: الأعلى حدّة عين في الكتالوج".into());
            }
            "country" => {
                ui.set_busy(true);
                fetch_channels(&st, ui.as_weak(), &arg);
            }
            "health-check" => {
                ui.set_busy(true);
                toast(&ui, "يُفحص بث أول ٨٠ قناة…");
                health_check(&st, ui.as_weak());
            }
            "epg-refresh" => {
                let url = st.lock().unwrap_or_else(|e| e.into_inner()).keys.get("epg").cloned().unwrap_or_default();
                if url.is_empty() {
                    ui.set_epg_text("دليل البرامج: يُدخل رابط XMLTV في الإعدادات فيُعرض الآن والتالي بجانب كل قناة".into());
                    return;
                }
                ui.set_busy(true);
                let st2 = st.clone();
                let weak2 = ui.as_weak();
                std::thread::spawn(move || match net::epg_now_next(&url) {
                    Ok(rows) => {
                        let now = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs() as i64).unwrap_or(0);
                        // (start, stop, title) per channel, chosen by time.
                        let mut by_channel: HashMap<String, Vec<(i64, i64, String)>> =
                            HashMap::new();
                        for (ch, title, start, stop) in rows {
                            if let Some(start) = xmltv_epoch(&start) {
                                let stop = xmltv_epoch(&stop).unwrap_or(start + 3600);
                                by_channel.entry(ch).or_default().push((start, stop, title));
                            }
                        }
                        let mut matched = 0;
                        {
                            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            for c in s.channels.iter_mut() {
                                if let Some(progs) = by_channel.get(&c.tvg_id) {
                                    let mut sorted = progs.clone();
                                    sorted.sort_by_key(|p| p.0);
                                    let current = sorted.iter()
                                        .find(|p| p.0 <= now && now < p.1);
                                    let upcoming = sorted.iter().find(|p| p.0 > now);
                                    if current.is_some() || upcoming.is_some() {
                                        c.now = current.map(|p| p.2.clone()).unwrap_or_default();
                                        c.next = upcoming.map(|p| p.2.clone()).unwrap_or_default();
                                        matched += 1;
                                    }
                                }
                            }
                        }
                        let st3 = st2.clone();
                        spawn_ui(weak2, move |ui| {
                            ui.set_busy(false);
                            ui.set_epg_text(format!("حُدّث الدليل: {matched} قناة ببرامج الآن والتالي").into());
                            refresh_channels(&ui, &st3);
                        });
                    }
                    Err(e) => spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_epg_text(format!("الدليل: {e}").into());
                    }),
                });
            }
            "sport" | "sports-refresh" => {
                ui.set_busy(true);
                let league = if arg.is_empty() { let cur=st.lock().unwrap_or_else(|e|e.into_inner()).sport.clone(); if cur.is_empty(){"كرة القدم".to_string()}else{cur} } else { st.lock().unwrap_or_else(|e|e.into_inner()).sport=arg.clone(); arg.clone() };
                fetch_sports(&st, ui.as_weak(), &league);
            }
            "music" => {
                ui.set_busy(true);
                let q = match arg.as_str() {
                    "الرائج" => None,
                    "هادئ" => Some("lofi chill".to_string()),
                    "حماسي" => Some("workout hits".to_string()),
                    "كلاسيكي" => Some("arabic classics".to_string()),
                    _ => Some(ui.get_search_text().to_string()),
                };
                fetch_music(&st, ui.as_weak(), q);
            }
            "music-toggle" => {
                let playing = !st.lock().unwrap_or_else(|e| e.into_inner()).music_playing;
                if control_or_toast(&ui,
                    if playing { "resumePlayback" } else { "pausePlayback" }, "") {
                    st.lock().unwrap_or_else(|e| e.into_inner()).music_playing = playing;
                    ui.set_music_playing(playing);
                }
            }
            "yt-search" => {
                let q = ui.get_search_text().to_string();
                let (_key, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (s.keys.get("youtube").cloned().unwrap_or_default(), key_on(&s, "youtube"))
                };
                if !on {
                    ui.set_status("يوتيوب متوقف من زر تشغيله في الإعدادات".into());
                } else if q.trim().is_empty() {
                    ui.set_status("يُكتب بحث يوتيوب أولًا".into());
                } else {
                    ui.set_busy(true);
                    let st2 = st.clone();
                    let weak2 = ui.as_weak();
                    std::thread::spawn(move || match net::youtube_search(&q) {
                        Ok(v) => {
                            st2.lock().unwrap_or_else(|e| e.into_inner()).yt = v;
                            let st3 = st2.clone();
                            spawn_ui(weak2, move |ui| {
                                ui.set_busy(false);
                                refresh_simple(&ui, &st3);
                            });
                        }
                        Err(e) => spawn_ui(weak2, move |ui| {
                            ui.set_busy(false);
                            ui.set_status(format!("يوتيوب: {e}").into());
                        }),
                    });
                }
            }
            "yt-trending" => {
                let (_key, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (s.keys.get("youtube").cloned().unwrap_or_default(), key_on(&s, "youtube"))
                };
                if !on {
                    ui.set_status("يوتيوب متوقف من زر تشغيله في الإعدادات".into());
                    return;
                }
                ui.set_busy(true);
                let st2 = st.clone();
                let weak2 = ui.as_weak();
                std::thread::spawn(move || match net::youtube_trending() {
                    Ok(v) => {
                        st2.lock().unwrap_or_else(|e| e.into_inner()).yt = v;
                        let st3 = st2.clone();
                        spawn_ui(weak2, move |ui| {
                            ui.set_busy(false);
                            refresh_simple(&ui, &st3);
                        });
                    }
                    Err(e) => spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_status(format!("يوتيوب: {e}").into());
                    }),
                });
            }
            "scan-files" => {
                ui.set_busy(true);
                scan_files_async(&st, ui.as_weak());
            }
            "dl-add" => {
                let url = ui.get_dl_url().to_string();
                if url.starts_with("http") {
                    add_download(&ui, &st, url, Vec::new());
                } else {
                    ui.set_status("يُلصق رابط تنزيل مباشر يبدأ بـ http".into());
                }
            }
            "actor-works" => {
                let name = ui.get_actor_name().to_string();
                ui.set_page(8);
                ui.set_search_text(name.clone().into());
                ui.invoke_search_changed(name.into());
            }
            "studio-works" => {
                let name = ui.get_studio_name().to_string();
                let s = st.lock().unwrap_or_else(|e| e.into_inner());
                ui.set_search_items(model(
                    s.catalogue.iter().filter(|t| t.studio == name).map(|t| to_item(&s, t)).collect(),
                ));
                ui.set_page(8);
                ui.set_status(format!("إنتاجات {name}").into());
            }
            "save-keys" => {
                {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    // Fields show stored values, so blank erases that key.
                    for (slot, val) in [
                        ("tmdb", ui.get_key_tmdb()), ("gemini", ui.get_key_gemini()),
                        ("simkl", ui.get_key_simkl()), ("mdblist", ui.get_key_mdblist()),
                        ("youtube", ui.get_key_youtube()), ("epg", ui.get_epg_url()),
                    ] {
                        s.keys.insert(slot.into(), val.trim().into());
                    }
                }
                let secure_ok = persist(&st);
                ui.set_busy(true);
                if secure_ok {
                    ui.set_status("حُفظت المفاتيح مشفرة على الجهاز وستُتحقق عند أول استخدام".into());
                } else {
                    let note = st.lock().unwrap_or_else(|e| e.into_inner()).secure_note.clone();
                    ui.set_status(note.into());
                }
                fetch_tmdb(&st, ui.as_weak());
                if effective_key(&st.lock().unwrap_or_else(|e| e.into_inner()), "tmdb").is_empty() {
                    ui.set_busy(false);
                }
            }
            "link-simkl" => {
                let (id, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (effective_key(&s, "simkl"), key_on(&s, "simkl"))
                };
                if !on {
                    ui.set_status("Simkl متوقف من زر تشغيله في الإعدادات".into());
                } else if id.is_empty() {
                    ui.set_status("يُدخل معرّف عميل Simkl ويُحفظ أولًا".into());
                } else {
                    ui.set_busy(true);
                    ui.set_status("يُطلب رمز ربط Simkl…".into());
                    let weak2 = ui.as_weak();
                    let st2 = st.clone();
                    std::thread::spawn(move || {
                        let weak3 = weak2.clone();
                        let r = net::simkl_link(&id, move |msg| {
                            spawn_ui(weak3.clone(), move |ui| ui.set_status(msg.into()));
                        });
                        match r {
                            Ok(token) => {
                                st2.lock().unwrap_or_else(|e| e.into_inner())
                                    .keys.insert("simkl_token".into(), token);
                                persist(&st2);
                                spawn_ui(weak2, move |ui| {
                                    ui.set_busy(false);
                                    ui.set_status("اكتمل ربط Simkl وحُفظ رمزه على الجهاز — تُستخدم «مزامنة Simkl» لجلب المكتبة".into());
                                });
                            }
                            Err(e) => spawn_ui(weak2, move |ui| {
                                ui.set_busy(false);
                                ui.set_status(format!("تعذّر ربط Simkl: {e}").into());
                            }),
                        }
                    });
                }
            }
            "sync-simkl" => {
                let (id, token, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (effective_key(&s, "simkl"),
                     s.keys.get("simkl_token").cloned().unwrap_or_default(),
                     key_on(&s, "simkl"))
                };
                if !on {
                    ui.set_status("Simkl متوقف من زر تشغيله في الإعدادات".into());
                } else if id.is_empty() || token.is_empty() {
                    ui.set_status("يُربط Simkl برمز جهاز أولًا ثم تُجرى المزامنة".into());
                } else {
                    ui.set_busy(true);
                    let weak2 = ui.as_weak();
                    std::thread::spawn(move || {
                        let r = net::simkl_sync(&id, &token);
                        spawn_ui(weak2, move |ui| {
                            ui.set_busy(false);
                            ui.set_status(match r {
                                Ok(msg) => msg.into(),
                                Err(e) => format!("تعذّرت مزامنة Simkl: {e}").into(),
                            });
                        });
                    });
                }
            }
            "sync-mdblist" => {
                let (key, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (effective_key(&s, "mdblist"), key_on(&s, "mdblist"))
                };
                if !on {
                    ui.set_status("MDBList متوقف من زر تشغيله في الإعدادات".into());
                } else if key.is_empty() {
                    ui.set_status("يُدخل مفتاح MDBList ويُحفظ أولًا".into());
                } else {
                    ui.set_busy(true);
                    let weak2 = ui.as_weak();
                    std::thread::spawn(move || {
                        let r = net::mdblist_sync(&key);
                        spawn_ui(weak2, move |ui| {
                            ui.set_busy(false);
                            ui.set_status(match r {
                                Ok(msg) => msg.into(),
                                Err(e) => format!("تعذّرت مزامنة MDBList: {e}").into(),
                            });
                        });
                    });
                }
            }
            "back" => {
                // Visible back button (detail pages): logical parent page,
                // never an exit. Settings subpages return to the hub (25),
                // detail/source/player unwind 12 -> 11 -> 9 -> home (4).
                let target = match ui.get_page() {
                    12 => 11,
                    11 => 9,
                    14 => 13,
                    15 | 16 | 17 | 18 | 21 | 26 | 27 | 28 | 29 | 30 => 25,
                    2 | 3 => 1,
                    _ => 4,
                };
                ui.set_page(target);
                ui.set_status("".into());
                match target {
                    4 => refresh_home(&ui, &st),
                    9 => refresh_selected(&ui, &st),
                    13 => refresh_channels(&ui, &st),
                    25 | 26 => refresh_simple(&ui, &st),
                    _ => {}
                }
            }
            "copy-diag" => {
                let text = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    let diag = build_diag(&s);
                    s.diag = diag.clone();
                    diag
                };
                refresh_simple(&ui, &st);
                if platform::copy_text(&text) {
                    toast(&ui, "نُسخ تقرير التشخيص وسبب آخر إغلاق");
                } else {
                    toast(&ui, "تعذّر النسخ على هذا الجهاز — يُستخدم زر المشاركة");
                }
            }
            "share-diag" => {
                let text = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    let diag = build_diag(&s);
                    s.diag = diag.clone();
                    diag
                };
                refresh_simple(&ui, &st);
                platform::share(&text);
            }
            "bug-report" => {
                platform::bug_report();
                toast(&ui, "تُلتقط لقطة وتُفتح ورقة المشاركة");
            }
            "diag-run" => {
                ui.invoke_nav(26);
                toast(&ui, "حُدّثت أرقام التشخيص");
            }
            "net-check" => {
                ui.set_busy(true);
                let weak2 = ui.as_weak();
                std::thread::spawn(move || {
                    let t0 = Instant::now();
                    let ok = net::check_stream("https://www.gstatic.com/generate_204", &[]);
                    let ms = t0.elapsed().as_millis();
                    spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_offline(!ok);
                        ui.set_status(if ok {
                            format!("الشبكة تعمل — زمن الاستجابة {ms} مللي ثانية").into()
                        } else {
                            "لا اتصال بالشبكة حاليًا".into()
                        });
                    });
                });
            }
            "clear-cache" => {
                st.lock().unwrap_or_else(|e| e.into_inner()).poster_bytes.clear();
                toast(&ui, "مُسحت ذاكرة الملصقات المؤقتة");
            }
            "sim-offline" => {
                let now = !ui.get_offline();
                ui.set_offline(now);
                toast(&ui, if now { "حالة انقطاع الاتصال" } else { "عاد الاتصال" });
            }
            "update-check" => {
                ui.set_busy(true);
                let weak2 = ui.as_weak();
                std::thread::spawn(move || {
                    let r = net::get_json("https://api.github.com/repos/halhudhli/falcon/releases/latest");
                    spawn_ui(weak2, move |ui| {
                        ui.set_busy(false);
                        ui.set_status(match r {
                            Ok(v) => format!("أحدث إصدار منشور: {}",
                                v["tag_name"].as_str().unwrap_or("غير معروف")).into(),
                            Err(e) => format!("تعذّر فحص التحديثات: {e}").into(),
                        });
                    });
                });
            }
            _ => {}
        }
    });
}

fn toggle_library(ui: &AppWindow, st: &Shared, id: i32) {
    let added = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        if s.library.contains(&id) {
            s.library.remove(&id);
            false
        } else {
            s.library.insert(id);
            true
        }
    };
    persist(st);
    refresh_simple(ui, st);
    toast(ui, if added { "أُضيف إلى قائمتي" } else { "أُزيل من قائمتي" });
}

fn add_download(ui: &AppWindow, st: &Shared, url: String, headers: Vec<(String, String)>) {
    let low = url.to_lowercase();
    if low.contains(".m3u8") || low.contains(".mpd") {
        toast(ui, "هذا بث HLS/DASH لا يُنزَّل كملف — يُختار مصدر ملف مباشر");
        return;
    }
    let name = url
        .rsplit('/')
        .next()
        .unwrap_or("download")
        .split('?')
        .next()
        .unwrap_or("download")
        .to_string();
    let dir = data_dir().join("downloads");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(if name.is_empty() || !name.contains('.') {
        format!("falcon-{}.mp4", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0))
    } else {
        name.clone()
    });
    let idx = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.downloads.push(Download {
            name,
            url,
            path: path.to_string_lossy().into_owned(),
            done: 0,
            total: 0,
            running: false,
            finished: false,
            headers,
        });
        s.downloads.len() - 1
    };
    persist(st);
    ui.set_page(18);
    refresh_simple(ui, st);
    start_download(st, ui.as_weak(), idx);
    toast(ui, "بدأ التنزيل — يُوقف ويُستأنف بلمس صفه");
}

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: slint::android::AndroidApp) {
    install_panic_hook();
    log_stage("android_main entered (Falcon 1.0.1)");
    *platform::VM.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.vm_as_ptr() as usize);
    *platform::ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.activity_as_ptr() as usize);
    match slint::android::init(app) {
        Ok(()) => log_stage("slint android init ok"),
        Err(e) => {
            log_stage(&format!("slint android init failed: {e:?}"));
            return;
        }
    }
    // First attempt with embedded Arabic fonts; if anything panics before the
    // event loop is running, retry once without font registration instead of
    // dying silently.
    if std::panic::catch_unwind(run_app).is_err() {
        log_stage("run_app panicked; retrying without embedded fonts");
        SKIP_FONTS.store(true, Ordering::SeqCst);
        if std::panic::catch_unwind(run_app).is_err() {
            log_stage("retry also panicked; see falcon-crash.txt / logcat tag Falcon");
        }
    }
    log_stage("android_main returning");
}

#[cfg(not(target_os = "android"))]
fn main() {
    run_app();
}
