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
    player_title: String,
    player_audio: bool,
    player_playing: bool,
    player_pos: f32,
    music_title: String,
    music_url: String,
    music_playing: bool,
    poster_bytes: HashMap<String, Vec<u8>>,
    diag: String,
    identity: i32,
    counters: HashMap<String, u64>,
    started: Option<Instant>,
}

type Shared = Arc<Mutex<State>>;

fn bump(st: &Shared, key: &str) {
    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
    *s.counters.entry(key.to_string()).or_insert(0) += 1;
}

fn persist(st: &Shared) {
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    let v = json!({
        "toggles": s.toggles,
        "keys": s.keys,
        "pins": s.pins,
        "library": s.library.iter().collect::<Vec<_>>(),
        "history": s.history,
        "profile": s.profile,
        "identity": s.identity,
        "nuvio": s.nuvio.as_ref().map(|n| json!({
            "backend": n.backend, "key": n.publishable_key,
            "access": n.access_token, "refresh": n.refresh_token,
            "user": n.user_id, "email": n.email,
        })),
        "addons": s.addons,
        "downloads": s.downloads.iter().map(|d| json!({
            "name": d.name, "url": d.url, "path": d.path,
            "done": d.done, "total": d.total, "finished": d.finished,
        })).collect::<Vec<_>>(),
    });
    let _ = std::fs::write(data_dir().join("falcon.json"), v.to_string());
}

fn restore(st: &Shared) {
    let Ok(text) = std::fs::read_to_string(data_dir().join("falcon.json")) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(o) = v["toggles"].as_object() {
        for (k, val) in o {
            s.toggles.insert(k.clone(), val.as_bool().unwrap_or(false));
        }
    }
    if let Some(o) = v["keys"].as_object() {
        for (k, val) in o {
            s.keys.insert(k.clone(), val.as_str().unwrap_or("").into());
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
    if v["nuvio"].is_object() {
        let n = &v["nuvio"];
        s.nuvio = Some(net::NuvioSession {
            backend: n["backend"].as_str().unwrap_or("").into(),
            publishable_key: n["key"].as_str().unwrap_or("").into(),
            access_token: n["access"].as_str().unwrap_or("").into(),
            refresh_token: n["refresh"].as_str().unwrap_or("").into(),
            user_id: n["user"].as_str().unwrap_or("").into(),
            email: n["email"].as_str().unwrap_or("").into(),
        });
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
            })
            .collect();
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
/// stays disabled even though the stored key remains saved.
fn effective_key(s: &State, name: &str) -> String {
    if key_on(s, name) {
        s.keys.get(name).cloned().unwrap_or_default()
    } else {
        String::new()
    }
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
    let s = st.lock().unwrap_or_else(|e| e.into_inner());
    let hero = find_title(&s, s.hero).or_else(|| s.catalogue.first());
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
    let cont: Vec<Item> = s
        .catalogue
        .iter()
        .filter(|t| t.progress > 0.0)
        .map(|t| to_item(&s, t))
        .collect();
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
        .filter(|x| x.id != t.id && x.genres.split('،').any(|g| t.genres.contains(g.trim())))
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
                if t.genres.contains(g) {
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
    if urls.is_empty() { return; }
    let st2 = st.clone();
    std::thread::spawn(move || {
        // Refresh an expired Nuvio session once, then re-pull addon URLs.
        let mut urls = urls;
        let mut session = session;
        if let Some(sess) = &session {
            if net::nuvio_addons(sess).is_err() {
                if let Ok((access, refresh)) = net::nuvio_refresh(sess) {
                    let fresh = net::NuvioSession {
                        backend: sess.backend.clone(),
                        publishable_key: sess.publishable_key.clone(),
                        access_token: access, refresh_token: refresh,
                        user_id: sess.user_id.clone(), email: sess.email.clone(),
                    };
                    if let Ok(fresh_urls) = net::nuvio_addons(&fresh) {
                        urls = fresh_urls;
                        {
                            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            s.addons = urls.clone();
                            s.nuvio = Some(net::NuvioSession {
                                backend: fresh.backend.clone(),
                                publishable_key: fresh.publishable_key.clone(),
                                access_token: fresh.access_token.clone(),
                                refresh_token: fresh.refresh_token.clone(),
                                user_id: fresh.user_id.clone(), email: fresh.email.clone(),
                            });
                        }
                        persist(&st2);
                        session = Some(fresh);
                    }
                }
            }
        }
        let (addons, failed) = net::fetch_addons(&urls);
        let (titles, rows, answered) = net::addon_catalogue(&addons);
        let progress = session.as_ref().map(|s| net::nuvio_progress(s)).unwrap_or_default();
        let n_addons = addons.len();
        let n_titles = titles.len();
        {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            s.addon_infos = addons;
            for t in titles {
                if let Some(existing) = s.catalogue.iter_mut().find(|x| x.id == t.id) {
                    *existing = t;
                } else {
                    s.catalogue.push(t);
                }
            }
            s.home_rows_data = rows;
            for (cid, _typ, _vid, frac, _at) in &progress {
                if let Some(t) = s.catalogue.iter_mut()
                    .find(|t| &t.content_id == cid || &t.imdb == cid) {
                    t.progress = *frac;
                }
            }
            if s.hero == 0 || find_title(&s, s.hero).is_none() {
                s.hero = s.home_rows_data.first()
                    .and_then(|(_, ids)| ids.first().copied())
                    .or_else(|| s.catalogue.first().map(|t| t.id)).unwrap_or(0);
            }
            s.catalogue_source = format!(
                "سحب فعلي من {n_addons} إضافة في حساب Nuvio · {answered} كتالوجًا أجاب · {n_titles} عملًا{}",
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
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.country = country.to_string();
    }
    let st2 = st.clone();
    std::thread::spawn(move || match net::iptv_country(code) {
        Ok(chans) => {
            let n = chans.len();
            st2.lock().unwrap_or_else(|e| e.into_inner()).channels = chans;
            bump(&st2, "iptv");
            let st3 = st2.clone();
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status(format!("جُلبت {n} قناة من iptv-org").into());
                refresh_channels(&ui, &st3);
            });
        }
        Err(e) => spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(format!("تعذر جلب القنوات: {e}").into());
        }),
    });
}

fn health_check(st: &Shared, weak: slint::Weak<AppWindow>) {
    let urls: Vec<(usize, String)> = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.channels.iter().enumerate().take(80).map(|(i, c)| (i, c.url.clone())).collect()
    };
    let st2 = st.clone();
    std::thread::spawn(move || {
        let chunks: Vec<Vec<(usize, String)>> = urls.chunks(10).map(|c| c.to_vec()).collect();
        let mut handles = Vec::new();
        for chunk in chunks {
            let st3 = st2.clone();
            handles.push(std::thread::spawn(move || {
                for (i, url) in chunk {
                    let ok = net::check_stream(&url);
                    let mut s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(c) = s.channels.get_mut(i) {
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
            st2.lock().unwrap_or_else(|e| e.into_inner()).matches = m;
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
    let (addons, title, ep, season, tmdb_key) = {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        (s.addon_infos.clone(),
         find_title(&s, s.selected).cloned(),
         s.episode.max(1), s.season.max(1),
         effective_key(&s, "tmdb"))
    };
    let st2 = st.clone();
    std::thread::spawn(move || {
        let Some(mut title) = title else { return };
        if addons.is_empty() {
            spawn_ui(weak, move |ui| {
                ui.set_busy(false);
                ui.set_status("لا إضافات مسحوبة بعد — يُسجَّل الدخول إلى Nuvio لتُجلب إضافات الحساب فعليًا.".into());
            });
            return;
        }
        // Real meta first: episodes carry the exact video ids addons serve.
        net::addon_meta(&addons, &mut title);
        if title.imdb.is_empty() && !tmdb_key.is_empty() && title.tmdb_id > 0 {
            net::tmdb_details(&tmdb_key, &mut title);
            if title.content_id.is_empty() { title.content_id = title.imdb.clone(); }
        }
        let typ = if title.kind == "movie" { "movie" } else { "series" };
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
        let sources = net::addon_streams(&addons, typ, &video_id);
        let subs = net::addon_subtitles(&addons, typ, &video_id);
        let (n, n_subs, n_addons) = (sources.len(), subs.len(), addons.len());
        {
            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(slot) = s.catalogue.iter_mut().find(|x| x.id == title.id) {
                let progress = slot.progress;
                *slot = title.clone();
                slot.progress = progress;
            }
            s.sources = sources;
            s.subtitles = subs;
        }
        bump(&st2, "sources");
        let st3 = st2.clone();
        spawn_ui(weak, move |ui| {
            ui.set_busy(false);
            ui.set_status(if n == 0 {
                format!("سُئلت {n_addons} إضافة ولم ترجع مصادر لهذا العمل — قد يحتاج مصدرًا مدفوعًا أو لم يصدر بعد.")
            } else {
                format!("جُلب {n} مصدرًا و{n_subs} ترجمة فعليًا من إضافات Nuvio")
            }.into());
            refresh_selected(&ui, &st3);
        });
    });
}

// ---------------- downloads (resumable) ----------------
fn start_download(st: &Shared, weak: slint::Weak<AppWindow>, idx: usize) {
    let (url, path, done) = {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        let Some(d) = s.downloads.get_mut(idx) else { return };
        if d.running || d.finished {
            return;
        }
        d.running = true;
        let out = (d.url.clone(), d.path.clone(), d.done);
        let flag = Arc::new(AtomicBool::new(true));
        s.dl_flags.insert(idx, flag);
        out
    };
    let flag = st.lock().unwrap_or_else(|e| e.into_inner()).dl_flags.get(&idx).cloned().unwrap();
    let st2 = st.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<(), String> {
            let agent: ureq::Agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(3600)))
                .user_agent("Falcon/1.0")
                .build()
                .into();
            let mut req = agent.get(&url);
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
                let vm = jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM).unwrap();
                if let Ok(mut env) = vm.attach_current_thread() {
                    let activity = jni::objects::JObject::from_raw(act as jni::sys::jobject);
                    f(&mut env, &activity);
                    std::mem::forget(activity);
                };
            }
        }
    }

    pub fn play(url: &str, title: &str, audio: bool) { play_segments(url, title, audio, "", "", "") }

    pub fn play_segments(url: &str, title: &str, audio: bool, segments: &str, headers: &str, subs: &str) {
        let (url, title, segments, headers, subs) = (url.to_string(), title.to_string(), segments.to_string(), headers.to_string(), subs.to_string());
        with_env(|env, activity| {
            let cls = env.find_class("com/halhudhli/falcon/PlayerActivity");
            let Ok(cls) = cls else { return };
            let intent_cls = env.find_class("android/content/Intent").unwrap();
            let intent = env
                .new_object(&intent_cls, "(Landroid/content/Context;Ljava/lang/Class;)V", &[
                    jni::objects::JValue::Object(activity),
                    jni::objects::JValue::Object(&cls),
                ])
                .unwrap();
            for (k, v) in [("url", url.as_str()), ("title", title.as_str()), ("segments", segments.as_str()), ("headers", headers.as_str()), ("subtitles", subs.as_str()), ("engine", if audio { "native" } else { "mpv" })] {
                let jk = env.new_string(k).unwrap();
                let jv = env.new_string(v).unwrap();
                let _ = env.call_method(&intent, "putExtra",
                    "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
                    &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Object(&jv)]);
            }
            let jk = env.new_string("audio").unwrap();
            let _ = env.call_method(&intent, "putExtra",
                "(Ljava/lang/String;Z)Landroid/content/Intent;",
                &[jni::objects::JValue::Object(&jk), jni::objects::JValue::Bool(audio as u8)]);
            let _ = env.call_method(activity, "startActivity",
                "(Landroid/content/Intent;)V", &[jni::objects::JValue::Object(&intent)]);
        });
    }

    pub fn open_url(url: &str) {
        let url = url.to_string();
        with_env(|env, activity| {
            let uri_cls = env.find_class("android/net/Uri").unwrap();
            let jurl = env.new_string(&url).unwrap();
            let uri = env.call_static_method(&uri_cls, "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[jni::objects::JValue::Object(&jurl)]).unwrap().l().unwrap();
            let intent_cls = env.find_class("android/content/Intent").unwrap();
            let action = env.new_string("android.intent.action.VIEW").unwrap();
            let intent = env.new_object(&intent_cls,
                "(Ljava/lang/String;Landroid/net/Uri;)V",
                &[jni::objects::JValue::Object(&action), jni::objects::JValue::Object(&uri)]).unwrap();
            let _ = env.call_method(activity, "startActivity",
                "(Landroid/content/Intent;)V", &[jni::objects::JValue::Object(&intent)]);
        });
    }

    pub fn cast(url: &str, title: &str) {
        let (url, title) = (url.to_string(), title.to_string());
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
        let text = text.to_string();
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

    pub fn player_control(method: &str) {
        let method = method.to_string();
        with_env(|env, _| {
            if let Ok(cls) = env.find_class("com/halhudhli/falcon/PlayerActivity") {
                let _ = env.call_static_method(&cls, &method, "()V", &[]);
            }
        });
    }
}

#[cfg(not(target_os = "android"))]
mod platform {
    pub fn play(_url: &str, _title: &str, _audio: bool) {}
    pub fn play_segments(_u: &str, _t: &str, _a: bool, _s: &str, _h: &str, _b: &str) {}
    pub fn open_url(_url: &str) {}
    pub fn player_control(_method: &str) {}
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
        let text = text.to_string();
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

    pub fn bug_report() {}
    pub fn cast(_url: &str, _title: &str) {}
    pub fn share(_text: &str) {}
    pub fn request_media() {}
}

fn open_player(ui: &AppWindow, st: &Shared, url: String, title: String, sub: String, audio: bool) {
    {
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        s.player_url = url;
        s.player_segments = String::new();
        s.player_headers = String::new();
        s.player_subs = String::new();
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
    {
        // Build-time keys (CI secrets) fill only empty slots; manual entry wins.
        let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
        for (slot, baked) in [
            ("gemini", env!("FALCON_GEMINI_KEY")),
            ("simkl", env!("FALCON_SIMKL_KEY")),
            ("mdblist", env!("FALCON_MDBLIST_KEY")),
        ] {
            if s.keys.get(slot).map(|k| k.is_empty()).unwrap_or(true) && !baked.is_empty() {
                s.keys.insert(slot.into(), baked.into());
            }
        }
    }
    {
        let s = st.lock().unwrap_or_else(|e| e.into_inner());
        ui.set_identity(s.identity);
        log_stage(&format!("identity active: {}", s.identity));
        ui.set_profiles(model(PROFILES.iter().map(|p| slint::SharedString::from(*p)).collect::<Vec<_>>()));
        ui.set_key_tmdb(s.keys.get("tmdb").cloned().unwrap_or_default().into());
        // Injected keys are never shown in fields; blank means injected/manual none.
        ui.set_key_gemini("".into());
        ui.set_key_simkl("".into());
        ui.set_key_mdblist("".into());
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
                let has_session = st2.lock().unwrap_or_else(|e| e.into_inner()).nuvio.is_some();
                ui.set_page(if has_session { 2 } else { 1 });
                if has_session {
                    ui.set_status("جلسة Nuvio محفوظة — يُختار الملف الشخصي".into());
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
                    if st2.lock().unwrap_or_else(|e| e.into_inner()).matches.is_empty() {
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
                    let up = s.started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                    let counters: Vec<String> = s.counters.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                    s.diag = format!(
                        "المنصة: Rust + Slint (Femtovg) + مشغّل أندرويد الأصلي\nالهدف: ١٢٠ إطارًا فأكثر، حركة تحويل وشفافية فقط، صفوف افتراضية\nزمن الجلسة: {up} ثانية\nالكتالوج: {} عملًا ({})\nالقنوات: {} · الإضافات: {} · التنزيلات: {}\nعدادات الشبكة: {}\nالمفاتيح: أطوال فقط — TMDB {} · Gemini {} · Simkl {} · MDBList {} · YouTube {}",
                        s.catalogue.len(),
                        s.catalogue_source.clone(),
                        s.channels.len(),
                        s.addons.len(),
                        s.downloads.len(),
                        if counters.is_empty() { "لا طلبات بعد".into() } else { counters.join(" · ") },
                        s.keys.get("tmdb").map(|k| k.len()).unwrap_or(0),
                        s.keys.get("gemini").map(|k| k.len()).unwrap_or(0),
                        s.keys.get("simkl").map(|k| k.len()).unwrap_or(0),
                        s.keys.get("mdblist").map(|k| k.len()).unwrap_or(0),
                        s.keys.get("youtube").map(|k| k.len()).unwrap_or(0),
                    );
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
            {
                let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                s.selected = id;
                s.episode = 1;
                if !s.history.contains(&id) {
                    s.history.push(id);
                }
            }
            ui.set_chapter(0);
            refresh_selected(&ui, &st2);
            ui.set_page(9);
            // Real meta (episodes/cast/artwork) from the serving addon.
            let st3 = st2.clone();
            let weak2 = ui.as_weak();
            std::thread::spawn(move || {
                let (addons, title) = {
                    let s = st3.lock().unwrap_or_else(|e| e.into_inner());
                    (s.addon_infos.clone(), find_title(&s, id).cloned())
                };
                if let Some(mut t) = title {
                    if net::addon_meta(&addons, &mut t) {
                        {
                            let mut s = st3.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(slot) = s.catalogue.iter_mut().find(|x| x.id == id) {
                                let progress = slot.progress;
                                *slot = t;
                                slot.progress = progress;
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
                let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                ui.set_search_items(model(s.catalogue.iter().take(30)
                    .map(|t| to_item(&s, t)).collect()));
                ui.set_status(s.catalogue_source.clone().into());
                return;
            }
            ui.set_busy(true);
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
                    let src = st2.lock().unwrap_or_else(|e| e.into_inner()).sources.get(id as usize).cloned();
                    if let Some(src) = src {
                        let title = {
                            let s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            find_title(&s, s.selected).map(|t| t.name.clone()).unwrap_or_default()
                        };
                        open_player(&ui, &st2, src.url, title,
                            format!("{} · {}", src.name, src.title), false);
                    }
                }
                13 => {
                    let ch = st2.lock().unwrap_or_else(|e| e.into_inner()).channels.get(id as usize).cloned();
                    if let Some(ch) = ch {
                        open_player(&ui, &st2, ch.url, ch.name.clone(),
                            format!("بث مباشر · {}", ch.group), false);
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
                                        .ok().and_then(|v| v.into_iter().next());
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
                                            ui.set_status("لا نتيجة يوتيوب لهذه الأغنية".into());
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
                    st2.lock().unwrap_or_else(|e| e.into_inner()).selected = id;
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
                        let addons = net::nuvio_addons(&session).unwrap_or_default();
                        let n = addons.len();
                        {
                            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            s.nuvio = Some(session);
                            s.addons = addons;
                        }
                        persist(&st2);
                        bump(&st2, "nuvio");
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
                st.lock().unwrap_or_else(|e| e.into_inner()).selected = id;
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
                    Some(src) => add_download(&ui, &st, src.url),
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
                    (find_title(&s, s.selected).map(|t| t.name.clone()).unwrap_or_default(),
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
                            .ok().and_then(|v| v.into_iter().next());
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
                                ui.set_status("لا مقطع متاح لهذا العمل".into());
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
                let first = genres.split('·').next().unwrap_or("").trim().to_string();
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
                        .filter(|t| t.kind == kind && (arg == "الكل" || t.genres.contains(&arg)))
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
                let (url, title, audio, segments, headers, subs) = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.player_playing = true;
                    (s.player_url.clone(), s.player_title.clone(), s.player_audio, s.player_segments.clone(), s.player_headers.clone(), s.player_subs.clone())
                };
                ui.set_player_playing(true);
                if url.is_empty() {
                    toast(&ui, "لا مصدر محدد بعد");
                } else {
                    platform::play_segments(&url, &title, audio, &segments, &headers, &subs);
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
                let playing = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.player_playing = !s.player_playing;
                    s.player_playing
                };
                ui.set_player_playing(playing);
                platform::player_control(if playing { "resumePlayback" } else { "pausePlayback" });
            }
            "seek-back" | "seek-fwd" => {
                platform::player_control(if cmd == "seek-fwd" { "seekForward" } else { "seekBack" });
                toast(&ui, if cmd == "seek-fwd" { "قُدّم ١٠ ثوانٍ" } else { "رُجع ١٠ ثوانٍ" });
            }
            "sub-size" => { platform::player_control("cycleSubtitleSize"); }
            "sub-delay" => { platform::player_control("cycleSubtitleDelay"); }
            "sub-bg" => { platform::player_control("cycleSubtitleBackground"); }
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
            "subtitles" => {
                platform::player_control("cycleSubtitle");
                toast(&ui, "بُدّلت الترجمة في المشغّل");
            }
            "audio" => {
                platform::player_control("cycleAudio");
                toast(&ui, "بُدّل المسار الصوتي في المشغّل");
            }
            "speed" => {
                platform::player_control("cycleSpeed");
                toast(&ui, "بُدّلت سرعة التشغيل في المشغّل");
            }
            "sleep" => {
                platform::player_control("cycleSleepTimer");
                toast(&ui, "مؤقّت النوم: ٤٥ دقيقة، ولمسة أخرى تلغيه");
            }
            "skip-intro" => {
                let on = toggle_on(&st.lock().unwrap_or_else(|e| e.into_inner()), "skip_intro");
                if on {
                    platform::player_control("skipIntro");
                    toast(&ui, "تُخطيت المقدمة");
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
                let url = st.lock().unwrap_or_else(|e| e.into_inner()).player_url.clone();
                if url.starts_with("http") {
                    add_download(&ui, &st, url);
                } else {
                    toast(&ui, "هذا المصدر محلي أو بث مباشر لا يُنزَّل");
                }
            }
            "companion-ask" | "companion-search" => {
                let (key, enabled) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (s.keys.get("gemini").cloned().unwrap_or_default(), key_on(&s, "gemini"))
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
                    format!("اقترح أعمالًا تناسب هذا الوصف، بالعربية وباختصار: {}", ui.get_search_text())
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
                        format!("أنت مساعد Falcon. {ctx}\nأجب عن سؤال المستخدم عن هذا العمل تحديدًا، بالعربية الفصحى وباختصار ودون حرق للأحداث: {}", ui.get_companion_text())
                    } else {
                        format!("أجب بالعربية الفصحى وباختصار دون حرق للأحداث: {}", ui.get_companion_text())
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
                        let mut by_channel: HashMap<String, Vec<String>> = HashMap::new();
                        for (ch, title, _) in rows {
                            by_channel.entry(ch).or_default().push(title);
                        }
                        let mut matched = 0;
                        {
                            let mut s = st2.lock().unwrap_or_else(|e| e.into_inner());
                            for c in s.channels.iter_mut() {
                                if let Some(titles) = by_channel.get(&c.tvg_id) {
                                    c.now = titles.first().cloned().unwrap_or_default();
                                    c.next = titles.get(1).cloned().unwrap_or_default();
                                    matched += 1;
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
                let playing = {
                    let mut s = st.lock().unwrap_or_else(|e| e.into_inner());
                    s.music_playing = !s.music_playing;
                    s.music_playing
                };
                ui.set_music_playing(playing);
                platform::player_control(if playing { "resumePlayback" } else { "pausePlayback" });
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
                    add_download(&ui, &st, url);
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
                    s.keys.insert("tmdb".into(), ui.get_key_tmdb().trim().into());
                    // Blank = keep injected/existing; never erase or persist injected values from fields.
                    for (slot, val) in [("gemini", ui.get_key_gemini()), ("simkl", ui.get_key_simkl()), ("mdblist", ui.get_key_mdblist())] {
                        let v = val.trim();
                        if !v.is_empty() { s.keys.insert(slot.into(), v.into()); }
                    }
                    s.keys.insert("youtube".into(), ui.get_key_youtube().trim().into());
                    s.keys.insert("epg".into(), ui.get_epg_url().trim().into());
                }
                persist(&st);
                ui.set_busy(true);
                ui.set_status("حُفظت المفاتيح على الجهاز وستُتحقق عند أول استخدام".into());
                fetch_tmdb(&st, ui.as_weak());
                if effective_key(&st.lock().unwrap_or_else(|e| e.into_inner()), "tmdb").is_empty() {
                    ui.set_busy(false);
                }
            }
            "link-simkl" => {
                let (id, on) = {
                    let s = st.lock().unwrap_or_else(|e| e.into_inner());
                    (s.keys.get("simkl").cloned().unwrap_or_default(), key_on(&s, "simkl"))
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
                    (s.keys.get("simkl").cloned().unwrap_or_default(),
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
                    (s.keys.get("mdblist").cloned().unwrap_or_default(), key_on(&s, "mdblist"))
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
                    let ok = net::check_stream("https://www.gstatic.com/generate_204");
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

fn add_download(ui: &AppWindow, st: &Shared, url: String) {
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
