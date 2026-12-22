//! Screen glue: callbacks, account refresh fan-out, rendering models,
//! poster loading, playback launch. Network/disk never on the UI thread.

use crate::alerts;
use crate::bridge;
use crate::data::{CompanyRef, EntityPage, PersonRef, RowData, Title};
use crate::net::{addons, assistant, iptv, music, nuvio, servers, sports, tmdb, trackers, upcoming, youtube};
use crate::sched::parallel_map;
use crate::state::{applied_season, lock, rows_from_json, rows_to_json, sanitize_season, sanitize_season_mode, season_name, Shared};
use crate::Theme;
use crate::store;
use crate::taste;
use crate::{AppWindow, Card, Channel as UiChannel, ChipRow, Episode as UiEpisode, GenreBar, MatchRow, MusicRow, Row, SourceRow, TimelineRow, UpcomingRow, YtRow};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedPixelBuffer, SharedString, VecModel, Weak};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

thread_local! {
    static ROWS_MODEL: RefCell<Option<Rc<VecModel<Row>>>> = const { RefCell::new(None) };
    static GRID_MODEL: RefCell<Option<Rc<VecModel<Card>>>> = const { RefCell::new(None) };
    static CHANNELS_MODEL: RefCell<Option<Rc<VecModel<UiChannel>>>> = const { RefCell::new(None) };
    static UPCOMING_MODEL: RefCell<Option<Rc<VecModel<UpcomingRow>>>> = const { RefCell::new(None) };
    static CONTINUE_CARDS: RefCell<Option<Rc<VecModel<Card>>>> = const { RefCell::new(None) };
    static PEOPLE_MODEL: RefCell<Option<Rc<VecModel<ChipRow>>>> = const { RefCell::new(None) };
    static COMPANIES_MODEL: RefCell<Option<Rc<VecModel<ChipRow>>>> = const { RefCell::new(None) };
    static E_WORKS_MODEL: RefCell<Option<Rc<VecModel<Card>>>> = const { RefCell::new(None) };
    static E_GEMS_MODEL: RefCell<Option<Rc<VecModel<Card>>>> = const { RefCell::new(None) };
    static E_COLLABS_MODEL: RefCell<Option<Rc<VecModel<ChipRow>>>> = const { RefCell::new(None) };
    static YT_MODEL: RefCell<Option<Rc<VecModel<YtRow>>>> = const { RefCell::new(None) };
    static MUSIC_MODEL: RefCell<Option<Rc<VecModel<MusicRow>>>> = const { RefCell::new(None) };
    static COLLECTION_MODEL: RefCell<Option<Rc<VecModel<Card>>>> = const { RefCell::new(None) };
    static PROVIDERS_MODEL: RefCell<Option<Rc<VecModel<ChipRow>>>> = const { RefCell::new(None) };
    static SOURCES_MODEL: RefCell<Option<Rc<VecModel<SourceRow>>>> = const { RefCell::new(None) };
    static SOURCE_ADDONS_MODEL: RefCell<Option<Rc<VecModel<SourceRow>>>> = const { RefCell::new(None) };
}

fn card(t: &Title) -> Card {
    Card {
        id: t.id.clone().into(),
        typ: t.typ.clone().into(),
        name: t.name.clone().into(),
        meta: t.card_meta().into(),
        poster: Image::default(),
        progress: t.progress,
        rating: t.rating.clone().into(),
    }
}

fn decode_image(bytes: &[u8], w: u32, h: u32) -> Option<SharedPixelBuffer<slint::Rgba8Pixel>> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = img.thumbnail(w, h).to_rgba8();
    let (iw, ih) = img.dimensions();
    Some(SharedPixelBuffer::clone_from_slice(img.as_raw(), iw, ih))
}

/// Poster cache: decoded pixels in memory (bounded) + raw bytes
/// on disk, so scrolling back or reopening never re-downloads a
/// poster — the blue empty posters on the tablet were every
/// render re-fetching hundreds of full-size images with no cache.
static IMG_CACHE: std::sync::Mutex<Option<std::collections::HashMap<String, SharedPixelBuffer<slint::Rgba8Pixel>>>> =
    std::sync::Mutex::new(None);

fn img_cache_key(url: &str, w: u32) -> String {
    // shrink TMDB posters to card size at the source
    let url = url
        .replace("/t/p/original/", "/t/p/w342/")
        .replace("/t/p/w500/", "/t/p/w342/")
        .replace("/t/p/w780/", "/t/p/w342/");
    format!("{w}:{url}")
}

fn load_image(st: &Shared, url: String, w: u32, h: u32, apply: impl FnOnce(Image) + Send + 'static) {
    if url.is_empty() {
        return;
    }
    let key = img_cache_key(&url, w);
    let fetch_url = key.split_once(':').map(|(_, u)| u.to_string()).unwrap_or(url);
    {
        let mut guard = IMG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = guard.get_or_insert_with(Default::default);
        if let Some(buf) = cache.get(&key).cloned() {
            let _ = slint::invoke_from_event_loop(move || {
                apply(Image::from_rgba8(buf));
            });
            return;
        }
    }
    let pool = lock(st).pools.img.clone();
    pool.submit(move || {
        let disk = crate::store::data_dir()
            .join("imgcache")
            .join(format!("{:x}", md5ish(&key)));
        let bytes = std::fs::read(&disk).ok().or_else(|| {
            let b = crate::net::get_bytes(&fetch_url).ok()?;
            if let Some(parent) = disk.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&disk, &b);
            Some(b)
        });
        if let Some(bytes) = bytes {
            if let Some(buf) = decode_image(&bytes, w, h) {
                {
                    let mut guard = IMG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    let cache = guard.get_or_insert_with(Default::default);
                    if cache.len() > 400 {
                        cache.clear();
                    }
                    cache.insert(key, buf.clone());
                }
                let _ = slint::invoke_from_event_loop(move || {
                    apply(Image::from_rgba8(buf));
                });
            }
        }
    });
}

fn md5ish(s: &str) -> u64 {
    // FNV-1a, enough for a cache filename
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}


/// Push every player-setting value into the settings page (§12).
fn refresh_player_settings(ui: &AppWindow, st: &Shared) {
    let ps = lock(st).player.clone();
    ui.set_ps_old_shape(ps.old_shape);
    ui.set_ps_loading_ui(ps.loading_ui);
    ui.set_ps_loading_stages(ps.loading_stages);
    ui.set_ps_pause_details(ps.pause_details);
    ui.set_ps_content_warnings(ps.content_warnings);
    ui.set_ps_movie_recommendations(ps.movie_recommendations);
    ui.set_ps_mini_player(ps.mini_player);
    ui.set_ps_private_viewing(ps.private_viewing);
    ui.set_ps_player_type_label(ps.label("player_type").into());
    ui.set_ps_external_app_label(ps.label("external_app").into());
    ui.set_ps_send_subs_external(ps.send_subs_external);
    ui.set_ps_send_skip_external(ps.send_skip_external);
    ui.set_ps_seek_thumbnails(ps.seek_thumbnails);
    ui.set_ps_touch_gestures(ps.touch_gestures);
    ui.set_ps_swipe_seek(ps.swipe_seek);
    ui.set_ps_hold_speed(ps.hold_speed);
    ui.set_ps_hold_speed_value_label(ps.label("hold_speed_value").into());
    ui.set_ps_skip_back_label(ps.label("skip_back").into());
    ui.set_ps_skip_forward_label(ps.label("skip_forward").into());
    ui.set_ps_audio_lang_label(ps.label("audio_lang").into());
    ui.set_ps_audio_lang2_label(ps.label("audio_lang2").into());
    ui.set_ps_sub_lang_label(ps.label("sub_lang").into());
    ui.set_ps_sub_lang2_label(ps.label("sub_lang2").into());
    ui.set_ps_strip_sdh(ps.strip_sdh);
    ui.set_ps_forced_subs(ps.forced_subs);
    ui.set_ps_preferred_only(ps.preferred_only);
    ui.set_ps_sub_on_rewind(ps.sub_on_rewind);
    ui.set_ps_sub_on_mute(ps.sub_on_mute);
    ui.set_ps_sub_size_sp_label(ps.label("sub_size_sp").into());
    ui.set_ps_sub_bottom_label(ps.label("sub_bottom").into());
    ui.set_ps_sub_bold(ps.sub_bold);
    ui.set_ps_sub_font_label(ps.label("sub_font").into());
    ui.set_ps_sub_color_label(ps.label("sub_color").into());
    ui.set_ps_sub_back_label(ps.label("sub_back").into());
    ui.set_ps_sub_outline(ps.sub_outline);
    ui.set_ps_sub_outline_color_label(ps.label("sub_outline_color").into());
    ui.set_ps_sub_shadow(ps.sub_shadow);
    ui.set_ps_sub_shadow_strength_label(ps.label("sub_shadow_strength").into());
    ui.set_ps_libass_ass(ps.libass_ass);
    ui.set_ps_libass_mode_label(ps.label("libass_mode").into());
    ui.set_ps_libass_mpv(ps.libass_mpv);
    ui.set_ps_reuse_last_link(ps.reuse_last_link);
    ui.set_ps_reuse_period_label(ps.label("reuse_period").into());
    ui.set_ps_auto_source_label(ps.label("auto_source").into());
    ui.set_ps_auto_pattern(ps.auto_pattern.clone().into());
    ui.set_ps_auto_scope_label(ps.label("auto_scope").into());
    ui.set_ps_auto_addons(ps.auto_addons.clone().into());
    ui.set_ps_auto_extensions(ps.auto_extensions.clone().into());
    ui.set_ps_engine_label(ps.label("engine").into());
    ui.set_ps_renderer_label(ps.label("renderer").into());
    ui.set_ps_hwdec(ps.hwdec);
    ui.set_ps_yuv420p(ps.yuv420p);
    ui.set_ps_custom_buffer(ps.custom_buffer);
    ui.set_ps_buf_min_label(ps.label("buf_min").into());
    ui.set_ps_buf_max_label(ps.label("buf_max").into());
    ui.set_ps_buf_start_label(ps.label("buf_start").into());
    ui.set_ps_buf_stall_label(ps.label("buf_stall").into());
    ui.set_ps_buf_back_label(ps.label("buf_back").into());
    ui.set_ps_buf_target_label(ps.label("buf_target").into());
    ui.set_ps_disk_cache_label(ps.label("disk_cache").into());
    ui.set_ps_disk_cache_size_label(ps.label("disk_cache_size").into());
    ui.set_ps_skip_intro(ps.skip_intro);
    ui.set_ps_auto_skip_label(ps.label("auto_skip").into());
    ui.set_ps_anime_skip(ps.anime_skip);
    ui.set_ps_anime_client_id(ps.anime_client_id.clone().into());
    ui.set_ps_submit_skip(ps.submit_skip);
    ui.set_ps_next_autoplay(ps.next_autoplay);
    ui.set_ps_next_fallback(ps.next_fallback);
    ui.set_ps_binge_pref(ps.binge_pref);
    ui.set_ps_binge_save(ps.binge_save);
    ui.set_ps_prefetch_next(ps.prefetch_next);
    ui.set_ps_next_mode_label(ps.label("next_mode").into());
    ui.set_ps_next_percent_label(ps.label("next_percent").into());
    ui.set_ps_next_minutes_label(ps.label("next_minutes").into());
    ui.set_ps_introdb_key(
        if lock(st).keys.contains_key("introdb") { "••••••" } else { "" }.into(),
    );
}

/// Settings JSON for the next player launch, with the per-title
/// content warning computed from real genres.
fn player_settings_json(st: &Shared) -> String {
    let s = lock(st);
    let mut doc = s.player.to_json();
    if s.player.content_warnings {
        if let Some(cur) = &s.current {
            let warn: Vec<&str> = cur
                .genres
                .iter()
                .filter(|g| {
                    let g = g.to_lowercase();
                    g.contains("horror") || g.contains("رعب") || g.contains("thriller")
                        || g.contains("إثارة") || g.contains("war") || g.contains("حرب")
                })
                .map(|g| g.as_str())
                .collect();
            if !warn.is_empty() {
                doc["_warn"] = serde_json::json!(format!("تحذير محتوى: {}", warn.join(" · ")));
            }
        }
    }
    doc.to_string()
}

fn sync_player_settings(st: &Shared) {
    bridge::set_player_settings(&player_settings_json(st));
}

/// Last working link saved by the player (SharedPreferences XML),
/// reused within its period for the same work (Mawj §3.5/§12.5).
fn saved_last_link(st: &Shared, typ: &str, video_id: &str) -> Option<(String, String, String)> {
    let ps = lock(st).player.clone();
    if !ps.reuse_last_link || ps.private_viewing {
        return None;
    }
    let path = store::data_dir()
        .parent()?
        .join("shared_prefs/player_link.xml");
    let text = std::fs::read_to_string(path).ok()?;
    let get = |k: &str| -> String {
        let pat = format!("name=\"{k}\">");
        text.split(&pat)
            .nth(1)
            .and_then(|r| r.split('<').next())
            .unwrap_or("")
            .replace("&amp;", "&")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
    };
    let url = get("url");
    let meta = get("meta");
    let ts: i64 = text
        .split("name=\"ts\" value=\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let parts: Vec<&str> = meta.split('\t').collect();
    if url.is_empty() || parts.len() < 3 || parts[1] != typ || parts[2] != video_id {
        return None;
    }
    let ttl = ps.reuse_ttl_secs();
    if ttl > 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        if ts <= 0 || now - ts > ttl * 1000 {
            return None;
        }
    }
    Some((url, get("headers"), meta))
}

/// Auto-source pick (Mawj §12.6): first good, or pattern match
/// within the chosen scope; falls back to first good.
fn auto_pick_source(st: &Shared) -> Option<usize> {
    let s = lock(st);
    let ps = &s.player;
    let playable = |x: &crate::data::Source| x.unplayable_reason.is_empty() && !x.url.is_empty();
    let in_scope = |x: &crate::data::Source| match ps.auto_scope.as_str() {
        "addons" => ps
            .auto_addons
            .split(',')
            .map(|a| a.trim().to_lowercase())
            .filter(|a| !a.is_empty())
            .any(|a| x.addon.to_lowercase().contains(&a)),
        "extensions" => ps
            .auto_extensions
            .split(',')
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .filter(|e| !e.is_empty())
            .any(|e| x.url.to_lowercase().contains(&format!(".{e}"))),
        _ => true,
    };
    if ps.auto_source == "regex" && !ps.auto_pattern.trim().is_empty() {
        if let Some(idx) = s.sources.iter().position(|x| {
            playable(x)
                && in_scope(x)
                && crate::player_settings::pattern_matches(
                    &ps.auto_pattern,
                    &format!("{} {} {}", x.addon, x.label, x.quality),
                )
        }) {
            return Some(idx);
        }
    }
    s.sources.iter().position(|x| playable(x) && in_scope(x))
        .or_else(|| s.sources.iter().position(|x| playable(x)))
}

fn toast(weak: &Weak<AppWindow>, msg: &str) {
    let msg = msg.to_string();
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_toast(msg.into());
        }
    });
}

/// Honest alerts state line for settings (passive Arabic).
fn alerts_note(st: &Shared) -> String {
    let (enabled, planned, muted) = {
        let s = lock(st);
        (s.alerts_enabled, s.alerts_plan.len(), s.alerts_muted.len())
    };
    if !enabled {
        return "التنبيهات موقوفة — عند التشغيل يُطلب إذن الإشعارات وتُجدول حلقات الأعمال المتابَعة".to_string();
    }
    if !bridge::alerts_permission() {
        return "التنبيهات مفعّلة لكن إذن الإشعارات غير ممنوح بعد — يُمنح من إعدادات النظام إن لم يظهر طلب الإذن".to_string();
    }
    let mut note = if planned > 0 {
        format!("{planned} تنبيهًا مجدولًا لحلقات قادمة من الأعمال المتابَعة")
    } else {
        "لا حلقات قادمة مجدولة بعد — تُجدول عند تحديث الحساب من بيانات الإضافات أو TMDB".to_string()
    };
    if muted > 0 {
        note.push_str(&format!(" · {muted} عملًا موقوفة تنبيهاته من صفحته"));
    }
    note
}

fn render_alerts_note(st: &Shared, weak: &Weak<AppWindow>) {
    let note = alerts_note(st);
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_alerts_note(note.into());
        }
    });
}

/// Recompute the schedule from the last dated episodes and hand it
/// to AlarmManager, or cancel everything when the switch is off.
/// The switch therefore disables alerts for real, not just in UI.
fn apply_alerts(st: &Shared, weak: &Weak<AppWindow>) {
    let (enabled, plan) = {
        let mut s = lock(st);
        s.alerts_plan = alerts::plan(&s.alerts_raw, &s.alerts_muted, alerts::now_epoch());
        let n = s.alerts_plan.len();
        let enabled = s.alerts_enabled;
        s.log(format!("episode alerts planned: {n} enabled={enabled}"));
        (s.alerts_enabled, s.alerts_plan.clone())
    };
    if enabled {
        bridge::alerts_schedule(&alerts::plan_json(&plan));
    } else {
        bridge::alerts_cancel();
    }
    render_alerts_note(st, weak);
}

fn set_status(weak: &Weak<AppWindow>, msg: &str, busy: bool) {
    let msg = msg.to_string();
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_status(msg.into());
            ui.set_busy(busy);
        }
    });
}

pub fn render_rows(st: &Shared, weak: &Weak<AppWindow>) {
    let rows = lock(st).rows.clone();
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        // hero = first title with a backdrop
        let hero = rows
            .iter()
            .flat_map(|r| r.titles.iter())
            .find(|t| !t.background.is_empty())
            .cloned();
        if let Some(h) = &hero {
            ui.set_has_hero(true);
            ui.set_hero_id(h.id.clone().into());
            ui.set_hero_typ(h.typ.clone().into());
            ui.set_hero_name(h.name.clone().into());
            ui.set_hero_meta(h.meta_line().into());
            ui.set_hero_overview(h.overview.clone().into());
            let weak3 = weak2.clone();
            load_image(&st2, h.background.clone(), 1280, 720, move |img| {
                if let Some(ui) = weak3.upgrade() {
                    ui.set_hero_backdrop(img);
                }
            });
        } else {
            ui.set_has_hero(false);
        }
        // continue-watching renders first, then «القادم», then the rest
        let has_continue = rows.first().is_some_and(|r| r.title == "متابعة المشاهدة");
        ui.set_has_continue(has_continue);
        let rest: &[RowData] = if has_continue { &rows[1..] } else { &rows };
        if has_continue {
            let cards: Rc<VecModel<Card>> = Rc::new(VecModel::default());
            for t in &rows[0].titles {
                cards.push(card(t));
            }
            ui.set_continue_row(Row {
                title: rows[0].title.clone().into(),
                cards: ModelRc::from(cards.clone()),
            });
            CONTINUE_CARDS.with(|m| *m.borrow_mut() = Some(cards));
            for (ci, t) in rows[0].titles.iter().enumerate() {
                if t.poster.is_empty() {
                    continue;
                }
                load_image(&st2, t.poster.clone(), 252, 378, move |img| {
                    CONTINUE_CARDS.with(|m| {
                        if let Some(cards) = m.borrow().as_ref() {
                            if let Some(mut c) = cards.row_data(ci) {
                                c.poster = img;
                                cards.set_row_data(ci, c);
                            }
                        }
                    });
                });
            }
        }
        let model: Rc<VecModel<Row>> = Rc::new(VecModel::default());
        for row in rest {
            let cards: Rc<VecModel<Card>> = Rc::new(VecModel::default());
            for t in &row.titles {
                cards.push(card(t));
            }
            model.push(Row {
                title: row.title.clone().into(),
                cards: ModelRc::from(cards),
            });
        }
        ui.set_rows(ModelRc::from(model.clone()));
        ROWS_MODEL.with(|m| *m.borrow_mut() = Some(model));
        // posters, visible rows first
        for (ri, row) in rest.iter().enumerate() {
            for (ci, t) in row.titles.iter().enumerate() {
                if t.poster.is_empty() {
                    continue;
                }
                load_image(&st2, t.poster.clone(), 252, 378, move |img| {
                    ROWS_MODEL.with(|m| {
                        if let Some(model) = m.borrow().as_ref() {
                            if let Some(row) = model.row_data(ri) {
                                if let Some(mut c) = row.cards.row_data(ci) {
                                    c.poster = img;
                                    row.cards.set_row_data(ci, c);
                                }
                            }
                        }
                    });
                });
            }
        }
    });
}

fn render_grid(st: &Shared, weak: &Weak<AppWindow>, titles: Vec<Title>) {
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<Card>> = Rc::new(VecModel::default());
        for t in &titles {
            model.push(card(t));
        }
        ui.set_grid(ModelRc::from(model.clone()));
        GRID_MODEL.with(|m| *m.borrow_mut() = Some(model));
        for (ci, t) in titles.iter().enumerate() {
            if t.poster.is_empty() {
                continue;
            }
            load_image(&st2, t.poster.clone(), 252, 378, move |img| {
                GRID_MODEL.with(|m| {
                    if let Some(model) = m.borrow().as_ref() {
                        if let Some(mut c) = model.row_data(ci) {
                            c.poster = img;
                            model.set_row_data(ci, c);
                        }
                    }
                });
            });
        }
    });
}

/// «القادم» model shared by the home section and its full page;
/// countdown recomputed at render from the stored release day.
fn render_upcoming(st: &Shared, weak: &Weak<AppWindow>) {
    let (items, note) = {
        let s = lock(st);
        (s.upcoming.clone(), s.upcoming_note.clone())
    };
    let today = upcoming::today_days();
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<UpcomingRow>> = Rc::new(VecModel::default());
        for u in &items {
            model.push(UpcomingRow {
                id: u.title.id.clone().into(),
                typ: u.title.typ.clone().into(),
                name: u.title.name.clone().into(),
                detail: format!("{} · {}", u.label, u.source).into(),
                when: format!(
                    "{} · {}",
                    upcoming::countdown(u.days - today),
                    upcoming::date_label(u.days)
                )
                .into(),
                poster: Image::default(),
            });
        }
        ui.set_upcoming(ModelRc::from(model.clone()));
        ui.set_upcoming_note(note.into());
        UPCOMING_MODEL.with(|m| *m.borrow_mut() = Some(model));
        for (ci, u) in items.iter().enumerate() {
            if u.title.poster.is_empty() {
                continue;
            }
            load_image(&st2, u.title.poster.clone(), 252, 378, move |img| {
                UPCOMING_MODEL.with(|m| {
                    if let Some(model) = m.borrow().as_ref() {
                        if let Some(mut c) = model.row_data(ci) {
                            c.poster = img;
                            model.set_row_data(ci, c);
                        }
                    }
                });
            });
        }
    });
}

fn account_line(st: &Shared) -> String {
    let s = lock(st);
    match &s.session {
        Some(sess) => format!(
            "{} · {} إضافة",
            s.profiles.first().cloned().unwrap_or_else(|| sess.email.clone()),
            s.addons.len()
        ),
        None => if s.account_note.is_empty() {
            "دون حساب — يُسجَّل الدخول إلى Nuvio".to_string()
        } else {
            format!("دون حساب — {}", s.account_note)
        },
    }
}

/// Full account refresh: addons -> manifests -> catalogs -> rows,
/// continue-watching from progress, TMDB rows if a key exists.
/// Runs on the network pool; fan-out capped at 6 concurrent.
pub fn refresh_account(st: &Shared, weak: &Weak<AppWindow>) {
    let (pool, session, tmdb_key) = {
        let mut s = lock(st);
        s.generation += 1;
        (
            s.pools.net.clone(),
            s.session.clone(),
            s.keys.get("tmdb").cloned().unwrap_or_default(),
        )
    };
    let gen = lock(st).generation;
    set_status(weak, "يُسحب الكتالوج من الإضافات…", true);
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let mut rows: Vec<RowData> = Vec::new();
        let mut cont_titles: Vec<Title> = Vec::new();
        let mut note = String::new();
        if let Some(mut sess) = session {
            // NuvioMobile order: validate/refresh session, pull
            // profiles, pull addons for the active profile
            // (eq profile_id), then catalogs + progress + library
            // for that same profile. Every part announces itself.
            if sess.expiring_soon() {
                if let Ok(ns) = nuvio::refresh(&sess) {
                    sess = ns;
                    let mut s = lock(&st2);
                    s.session = Some(sess.clone());
                    s.persist();
                    s.log("nuvio session refreshed before expiry");
                }
            }
            let profiles_res = nuvio::profiles_result(&sess);
            let profiles = profiles_res.clone().unwrap_or_default();
            // Two different profile numbers, never conflated:
            // active_pid is the owner's profile (Zoro) and owns
            // watch progress + library; addons_pid is where the
            // addon rows live (profile 1 when the active profile
            // is flagged uses_primary_addons, as NuvioMobile).
            // Using the addons number for progress/library pulled
            // another profile's empty rows — «ولا وحدة».
            let active_pid = if sess.profile_id > 0
                && (profiles.is_empty() || profiles.iter().any(|(i, _, _)| *i == sess.profile_id))
            {
                sess.profile_id
            } else {
                profiles.first().map(|(i, _, _)| *i).unwrap_or(1)
            };
            let pname = profiles.iter().find(|(i, _, _)| *i == active_pid)
                .map(|(_, n, _)| n.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| sess.profile_name.clone());
            let uses_primary = profiles.iter()
                .find(|(i, _, _)| *i == active_pid)
                .map(|(_, _, u)| *u)
                .unwrap_or(false);
            let addons_pid0 = if uses_primary { 1 } else { active_pid };
            let addons_res = nuvio::account_addons_profile(&sess, addons_pid0).and_then(|rows| {
                if rows.iter().any(|r| r.enabled) || profiles.len() <= 1 {
                    Ok((rows, addons_pid0))
                } else {
                    // Honest fallback: scan other profiles so the
                    // owner's addons are never silently zero. Only
                    // the addons source moves; progress/library
                    // stay on active_pid below.
                    for (i, _, _) in &profiles {
                        if *i == addons_pid0 { continue; }
                        if let Ok(r2) = nuvio::account_addons_profile(&sess, *i) {
                            if r2.iter().any(|r| r.enabled) {
                                return Ok((r2, *i));
                            }
                        }
                    }
                    Ok((rows, addons_pid0))
                }
            });
            match addons_res {
                Ok((all_rows, addons_pid)) => {
                    {
                        let mut s = lock(&st2);
                        s.profile_id = active_pid;
                        s.addons_profile_id = addons_pid;
                        if let Some(sess2) = &mut s.session {
                            sess2.profile_id = active_pid;
                            sess2.profile_name = pname.clone();
                        }
                        if !profiles.is_empty() {
                            s.profiles = profiles.iter().map(|(_, n, _)| n.clone()).collect();
                        }
                        s.persist();
                        s.log(format!(
                            "nuvio active profile {active_pid} ({pname}), addons profile {addons_pid}, {} profiles",
                            profiles.len()
                        ));
                    }
                    // Every account row is counted and announced:
                    // enabled, disabled, duplicate, broken, failed.
                    // The old count ran after dropping disabled and
                    // duplicates, so the line never said «من 17».
                    let account_count = all_rows.len();
                    let mut fetch: Vec<(String, String, bool)> = Vec::new();
                    let mut announced: Vec<String> = Vec::new();
                    let mut disabled = 0usize;
                    let mut duplicates = 0usize;
                    for r in all_rows.iter() {
                        let label = if r.name.trim().is_empty() {
                            r.url.split('/').nth(2).unwrap_or("إضافة").to_string()
                        } else {
                            r.name.clone()
                        };
                        if !r.enabled {
                            disabled += 1;
                            announced.push(format!("{label} — معطّلة في الحساب"));
                            continue;
                        }
                        if !r.url.starts_with("http") {
                            announced.push(format!("{label} — رابط غير صالح في الحساب"));
                            continue;
                        }
                        if fetch.iter().any(|(_, u, _)| u == &r.url) {
                            duplicates += 1;
                            announced.push(format!("{label} — مكررة الرابط في الحساب"));
                            continue;
                        }
                        fetch.push((label, r.url.clone(), true));
                    }
                    let account_urls: Vec<String> = fetch.iter().map(|(_, u, _)| u.clone()).collect();
                    if !account_urls.is_empty() {
                        let mut s = lock(&st2);
                        s.keys.insert("account_addons_cache".to_string(), account_urls.join("\n"));
                        s.persist();
                    } else if account_count == 0 {
                        // Account truly returned nothing: last good
                        // read stays visible, announced as cache.
                        let cached: Vec<String> = lock(&st2).keys.get("account_addons_cache")
                            .cloned().unwrap_or_default().lines()
                            .map(|u| u.trim().to_string())
                            .filter(|u| u.starts_with("http")).collect();
                        for u in cached {
                            fetch.push(("قراءة سابقة".to_string(), u, false));
                        }
                    }
                    for u in lock(&st2).keys.get("manual_addons").cloned().unwrap_or_default().lines() {
                        let u = u.trim().to_string();
                        if u.starts_with("http") && !fetch.iter().any(|(_, x, _)| x == &u) {
                            fetch.push(("إضافة يدوية".to_string(), u, false));
                        }
                    }
                    let fetched = parallel_map(fetch, 6, |(label, u, from_account)| {
                        let r = addons::fetch_manifest(&u)
                            .or_else(|_| addons::fetch_manifest(&u));
                        (label, from_account, r)
                    });
                    let mut ok = Vec::new();
                    let mut ok_account = 0usize;
                    let mut failed_account = 0usize;
                    for (label, from_account, r) in fetched {
                        match r {
                            Ok(a) => {
                                if from_account { ok_account += 1; }
                                ok.push(a);
                            }
                            Err(e) => {
                                if from_account { failed_account += 1; }
                                announced.push(format!("{label} — {e}"));
                            }
                        }
                    }
                    let base_note = if account_count == 0 && ok.is_empty() {
                        format!("الحساب رجع صفر إضافة في ملف {pname} — يُتحقق من إضافات الملف في Nuvio ثم تُعاد القراءة")
                    } else if account_count == 0 {
                        format!("الحساب رجع صفر إضافة — تُعرض آخر قراءة ناجحة ({} إضافة) وتُعاد القراءة بزر التحديث", ok.len())
                    } else {
                        let mut parts: Vec<String> = Vec::new();
                        if disabled > 0 { parts.push(format!("معطّلة {disabled}")); }
                        if duplicates > 0 { parts.push(format!("مكررة {duplicates}")); }
                        if failed_account > 0 { parts.push(format!("متعذّرة {failed_account}")); }
                        format!(
                            "قُرئت {ok_account} من {account_count} إضافة من ملف {pname} في الحساب{}",
                            if parts.is_empty() { String::new() } else { format!(" — {}", parts.join(" · ")) }
                        )
                    };
                    {
                        let mut s = lock(&st2);
                        s.log(format!(
                            "addons: active {active_pid} addons-profile {addons_pid} account {account_count}, {ok_account} ok, {failed_account} failed, {disabled} disabled, {duplicates} duplicate"
                        ));
                        s.addons_note = base_note.clone();
                        s.addons = ok.clone();
                        s.failed_addons = announced;
                    }
                    render_addons(&st2, &weak2);
                    // Catalogs in account order, capped fan-out.
                    // needs_extra catalogs are counted and announced,
                    // fetch failures are counted, neither is silent.
                    let mut jobs: Vec<(usize, addons::CatalogDef)> = Vec::new();
                    let mut catalogs_excluded = 0usize;
                    for (i, a) in ok.iter().enumerate() {
                        for def in a.catalogs.iter() {
                            if def.needs_extra {
                                catalogs_excluded += 1;
                            } else {
                                jobs.push((i, def.clone()));
                            }
                        }
                    }
                    let ok_ref = &ok;
                    let results = parallel_map(jobs, 6, |(i, def)| {
                        addons::catalog_row_result(&ok_ref[i], &def)
                    });
                    let mut catalogs_failed = 0usize;
                    for r in results {
                        match r {
                            Ok(Some(row)) => {
                                let mut seen = HashSet::new();
                                let mut row = row;
                                row.titles.retain(|t| seen.insert(format!("{}:{}", t.typ, t.id)));
                                if !row.titles.is_empty() {
                                    rows.push(row);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => catalogs_failed += 1,
                        }
                    }
                    // Library first: it also seeds names/posters for
                    // continue-watching works outside the catalogs.
                    let lib_res = nuvio::library_pull_result(&sess, active_pid);
                    let (lib, lib_note) = match &lib_res {
                        Ok(items) => (items.clone(), format!("مكتبة {}", items.len())),
                        Err(e) => (Vec::new(), format!("المكتبة تعذّرت: {e}")),
                    };
                    if lib_res.is_ok() {
                        let items: Vec<Title> = lib.iter().map(|(id, typ, name, poster, background)| Title {
                            id: id.clone(), typ: typ.clone(), name: name.clone(),
                            poster: poster.clone(), background: background.clone(),
                            ..Default::default()
                        }).collect();
                        lock(&st2).library = items;
                    }
                    // Continue watching from the active profile,
                    // with count or exact failure announced.
                    let progress_res = nuvio::watch_progress_result(&sess, active_pid);
                    let (progress, progress_note) = match &progress_res {
                        Ok(items) => (items.clone(), format!("متابعة مشاهدة {}", items.len())),
                        Err(e) => (Vec::new(), format!("متابعة المشاهدة تعذّرت: {e}")),
                    };
                    {
                        let mut s = lock(&st2);
                        for item in &progress {
                            let p = if item.pos > 10000.0 { item.pos / 1000.0 } else { item.pos };
                            let d = if item.dur > 10000.0 { item.dur / 1000.0 } else { item.dur };
                            s.progress.insert(format!("{}:{}", item.typ, item.video), (p, d));
                            s.progress.insert(format!("{}:{}", item.typ, item.id), (p, d));
                        }
                    }
                    push_local_progress(&st2, &sess);
                    if !progress.is_empty() {
                        let mut by_id: std::collections::HashMap<String, Title> =
                            std::collections::HashMap::new();
                        for row in &rows {
                            for t in &row.titles {
                                by_id.entry(format!("{}:{}", t.typ, t.id))
                                    .or_insert_with(|| t.clone());
                            }
                        }
                        for (id, typ, name, poster, background) in &lib {
                            by_id.entry(format!("{typ}:{id}")).or_insert_with(|| Title {
                                id: id.clone(), typ: typ.clone(), name: name.clone(),
                                poster: poster.clone(), background: background.clone(),
                                ..Default::default()
                            });
                        }
                        // Started but not finished; a work outside
                        // every loaded catalog still shows, named
                        // from the account row or addon meta.
                        let started: Vec<nuvio::ProgressItem> = progress.iter()
                            .filter(|item| item.pos > 0.0 && item.frac < 0.98)
                            .cloned()
                            .collect();
                        let missing: Vec<nuvio::ProgressItem> = started.iter()
                            .filter(|item| {
                                !by_id.contains_key(&format!("{}:{}", item.typ, item.id))
                                    && item.name.is_empty()
                            })
                            .take(12)
                            .cloned()
                            .collect();
                        let ok_for_meta = ok.clone();
                        let metas = parallel_map(missing, 6, |item| {
                            let t = addons::meta_title(&ok_for_meta, &item.typ, &item.id);
                            (format!("{}:{}", item.typ, item.id), t)
                        });
                        for (key, t) in metas {
                            if let Some(t) = t {
                                by_id.entry(key).or_insert(t);
                            }
                        }
                        let mut cont: Vec<Title> = Vec::new();
                        for item in &started {
                            let mut t = match by_id.get(&format!("{}:{}", item.typ, item.id)) {
                                Some(t) => t.clone(),
                                None if !item.name.is_empty() => Title {
                                    id: item.id.clone(), typ: item.typ.clone(),
                                    name: item.name.clone(), poster: item.poster.clone(),
                                    background: item.background.clone(),
                                    ..Default::default()
                                },
                                None => continue,
                            };
                            t.progress = item.frac;
                            if !cont.iter().any(|x: &Title| x.typ == t.typ && x.id == t.id) {
                                cont.push(t);
                            }
                        }
                        cont_titles = cont.clone();
                        if !cont.is_empty() {
                            rows.insert(0, RowData {
                                title: "متابعة المشاهدة".to_string(),
                                titles: cont,
                            });
                        }
                    }
                    let profs = nuvio::profiles(&sess);
                    if !profs.is_empty() { lock(&st2).profiles = profs; }
                    {
                        let mut s = lock(&st2);
                        s.log(format!(
                            "account pull: progress {} rows, library {} items, active profile {active_pid}, catalogs excluded {catalogs_excluded} failed {catalogs_failed}",
                            progress.len(), lib.len()
                        ));
                        let mut note = format!("{base_note} · {progress_note} · {lib_note}");
                        if catalogs_excluded > 0 {
                            note = format!("{note} · كتالوجات بشرط إضافي {catalogs_excluded}");
                        }
                        if catalogs_failed > 0 {
                            note = format!("{note} · كتالوجات متعذّرة {catalogs_failed}");
                        }
                        s.addons_note = note;
                    }
                    render_addons(&st2, &weak2);
                    let _ = &mut sess;
                }
                Err(e) if e.starts_with("401") || e.starts_with("403") => {
                    // one refresh attempt, persist rotated tokens at once
                    match nuvio::refresh(&sess) {
                        Ok(new_sess) => {
                            {
                                let mut s = lock(&st2);
                                s.session = Some(new_sess);
                                s.persist();
                                s.log("nuvio session refreshed");
                            }
                            note = "جُدّدت الجلسة — تُعاد المحاولة".to_string();
                            refresh_account(&st2, &weak2);
                            return;
                        }
                        Err(_) => {
                            note = "انتهت جلسة Nuvio — يُسجَّل الدخول من جديد".to_string();
                        }
                    }
                }
                Err(e) => {
                    note = format!("تعذّر سحب الإضافات: {e}");
                    lock(&st2).addons_note = note.clone();
                    render_addons(&st2, &weak2);
                }
            }
        }
        if lock(&st2).session.is_none() {
            let mut s = lock(&st2);
            if s.addons_note.is_empty() {
                s.addons_note = "لا جلسة Nuvio — تُقرأ الإضافات بعد تسجيل الدخول".into();
            }
            drop(s);
            render_addons(&st2, &weak2);
        }
        if !tmdb_key.is_empty() {
            rows.extend(tmdb::trending_rows(&tmdb_key));
        }
        let server_spec = lock(&st2).keys.get("jellyfin").cloned().unwrap_or_default();
        if server_spec.starts_with("jellyfin://") {
            match servers::jellyfin_row(&server_spec) {
                Ok(row) => rows.push(row),
                Err(e) => lock(&st2).log(format!("jellyfin failed: {e}")),
            }
        }
        if lock(&st2).generation != gen {
            return; // superseded
        }
        {
            // Distinct catalogs can share one Arabic title; the
            // row identity is title + first work, never title alone.
            let mut seen_rows = HashSet::new();
            rows.retain(|r| {
                let first = r.titles.first().map(|t| format!("{}:{}", t.typ, t.id)).unwrap_or_default();
                seen_rows.insert(format!("{}|{first}", r.title))
            });
            for r in &mut rows {
                r.titles.truncate(24);
            }
        }
        if !rows.is_empty() {
            store::cache_write("home", &rows_to_json(&rows));
            let mut s = lock(&st2);
            s.rows = rows;
            s.index_titles();
            let n = s.rows.len();
            s.log(format!("home rows: {n}"));
        }
        render_rows(&st2, &weak2);
        // «القادم»: followed-series episodes (addon meta) + TMDB
        // releases with the in-app key; honest note when no source.
        {
            let (addons_list, mut seeds) = {
                let s = lock(&st2);
                (s.addons.clone(), s.library.clone())
            };
            seeds.splice(0..0, cont_titles);
            let seeds_for_alerts = seeds.clone();
            let out = upcoming::collect(&addons_list, seeds, &tmdb_key);
            if lock(&st2).generation == gen {
                // Episode alerts plan from the same meta dates plus
                // TMDB next/last episode for followed series.
                let mut raw = out.episodes.clone();
                raw.extend(alerts::tmdb_raw(&seeds_for_alerts, &tmdb_key));
                let mut s = lock(&st2);
                for u in &out.items {
                    s.titles
                        .entry(format!("{}:{}", u.title.typ, u.title.id))
                        .or_insert_with(|| u.title.clone());
                }
                s.log(format!("upcoming: {}", out.items.len()));
                s.upcoming = out.items;
                s.upcoming_note = out.note;
                s.alerts_raw = raw;
                drop(s);
                render_upcoming(&st2, &weak2);
                apply_alerts(&st2, &weak2);
            }
        }
        sync_trackers(&st2, &weak2);
        let line = account_line(&st2);
        let weak3 = weak2.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak3.upgrade() {
                ui.set_account_line(line.into());
            }
        });
        set_status(&weak2, &note, false);
    });
}

fn set_tracker_lines(st: &Shared, weak: &Weak<AppWindow>) {
    let (simkl, mdb) = {
        let s = lock(st);
        (s.simkl_line.clone(), s.mdblist_line.clone())
    };
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_simkl_state(simkl.into());
            ui.set_mdblist_state(mdb.into());
        }
    });
}

/// Simkl + MDBList read sync. Honest states when a key/link is absent;
/// titles merge into the library, completed ids into the watched set.
pub fn sync_trackers(st: &Shared, weak: &Weak<AppWindow>) {
    tracker_completion_from_progress(st);
    let (pool, client_id, token, mdb_key) = {
        let s = lock(st);
        (
            s.pools.net.clone(),
            s.keys.get("simkl").cloned().unwrap_or_default(),
            s.keys.get("simkl_token").cloned().unwrap_or_default(),
            s.keys.get("mdblist").cloned().unwrap_or_default(),
        )
    };
    if client_id.is_empty() && mdb_key.is_empty() {
        let mut s = lock(st);
        s.simkl_line = "Simkl غير مربوط — يُدخل معرّف العميل ثم يُربط برمز PIN".to_string();
        s.mdblist_line = "MDBList غير مربوط — يُدخل المفتاح ثم تُطلب المزامنة".to_string();
        drop(s);
        set_tracker_lines(st, weak);
        render_taste(st, weak);
        return;
    }
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        if !client_id.is_empty() {
            let line = if token.is_empty() {
                "معرّف Simkl محفوظ — يُضغط «ربط Simkl برمز PIN» لإتمام الربط".to_string()
            } else {
                match trackers::simkl_sync(&client_id, &token) {
                    Ok(sync) => {
                        let mut s = lock(&st2);
                        for t in sync.titles {
                            s.titles
                                .entry(format!("{}:{}", t.typ, t.id))
                                .or_insert_with(|| t.clone());
                            if !s.library.iter().any(|x| x.id == t.id && x.typ == t.typ) {
                                s.library.push(t);
                            }
                        }
                        for w in sync.watched {
                            s.watched.insert(w);
                        }
                        s.log("simkl sync ok");
                        sync.line
                    }
                    Err(e) => {
                        lock(&st2).log(format!("simkl sync failed: {e}"));
                        format!("تعذّرت مزامنة Simkl: {e} — يُعاد الربط برمز PIN إن انتهى الرمز")
                    }
                }
            };
            lock(&st2).simkl_line = line;
        }
        if !mdb_key.is_empty() {
            let line = match trackers::mdblist_sync(&mdb_key) {
                Ok(sync) => {
                    let mut s = lock(&st2);
                    for t in sync.titles {
                        s.titles
                            .entry(format!("{}:{}", t.typ, t.id))
                            .or_insert_with(|| t.clone());
                        if !s.library.iter().any(|x| x.id == t.id && x.typ == t.typ) {
                            s.library.push(t);
                        }
                    }
                    s.log("mdblist sync ok");
                    sync.line
                }
                Err(e) => {
                    lock(&st2).log(format!("mdblist sync failed: {e}"));
                    format!("تعذّرت مزامنة MDBList: {e}")
                }
            };
            lock(&st2).mdblist_line = line;
        }
        set_tracker_lines(&st2, &weak2);
        render_taste(&st2, &weak2);
    });
}

/// Write-back: mirror one user action to Simkl/MDBList when linked.
/// Fire-and-forget on the network pool; a failure never blocks
/// playback or the UI, it only moves the diagnostics counters.
fn tracker_write(
    st: &Shared,
    title: Title,
    action: trackers::TrackerWrite,
    episode: Option<(i64, i64)>,
    progress_pct: f64,
) {
    let (pool, client_id, token, mdb_key) = {
        let s = lock(st);
        (
            s.pools.net.clone(),
            s.keys.get("simkl").cloned().unwrap_or_default(),
            s.keys.get("simkl_token").cloned().unwrap_or_default(),
            s.keys.get("mdblist").cloned().unwrap_or_default(),
        )
    };
    let simkl_on = !client_id.is_empty() && !token.is_empty();
    if !simkl_on && mdb_key.is_empty() {
        return;
    }
    let st2 = st.clone();
    pool.submit(move || {
        let mut results: Vec<(&str, Result<(), String>)> = Vec::new();
        if simkl_on {
            // A movie start is not sent to Simkl (watching would be
            // rewritten to completed); its completion still is.
            if !(action == trackers::TrackerWrite::Watching && title.typ == "movie") {
                results.push((
                    "Simkl",
                    trackers::simkl_write(&client_id, &token, &title, action),
                ));
            }
        }
        if !mdb_key.is_empty() {
            results.push((
                "MDBList",
                trackers::mdblist_write(&mdb_key, &title, action, episode, progress_pct),
            ));
        }
        let mut s = lock(&st2);
        for (svc, r) in results {
            match r {
                Ok(()) => {
                    s.tracker_write_ok += 1;
                    s.tracker_write_last =
                        format!("{svc}: {} — {}", action.label(), title.name);
                    s.log(format!("tracker write ok {svc} {}", action.label()));
                }
                Err(e) => {
                    s.tracker_write_fail += 1;
                    s.tracker_write_last =
                        format!("{svc}: تعذّر {} — {}", action.label(), title.name);
                    s.log(format!("tracker write failed {svc} {}: {e}", action.label()));
                }
            }
        }
    });
}

/// Playback completion from the player's saved progress: at >=90%
/// the movie/episode is mirrored as watched. Runs when trackers
/// sync (startup, after account refresh, manual sync); deduped per
/// video until it is played again.
fn tracker_completion_from_progress(st: &Shared) {
    let path = crate::store::data_dir().join("progress.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let id = v["id"].as_str().unwrap_or("").to_string();
    let typ = v["typ"].as_str().unwrap_or("").to_string();
    let video = v["video"].as_str().unwrap_or("").to_string();
    let pos = v["pos"].as_f64().unwrap_or(0.0);
    let dur = v["dur"].as_f64().unwrap_or(0.0);
    if id.is_empty() || dur <= 0.0 || pos / dur < 0.90 {
        return;
    }
    {
        let mut s = lock(st);
        let key = format!("{typ}:{video}");
        if s.tracker_last_completion == key {
            return;
        }
        s.tracker_last_completion = key;
        s.watched.insert(format!("{typ}:{id}"));
    }
    let title = Title {
        id,
        typ: typ.clone(),
        ..Default::default()
    };
    let action = if typ == "movie" {
        trackers::TrackerWrite::WatchedTitle
    } else {
        match trackers::parse_episode(&video) {
            Some((season, episode)) => {
                trackers::TrackerWrite::WatchedEpisode { season, episode }
            }
            None => trackers::TrackerWrite::WatchedTitle,
        }
    };
    tracker_write(st, title, action, trackers::parse_episode(&video), 100.0);
}

/// PIN link: request a code, show it, poll until approved/expired.
/// Runs on one network-pool worker; the token is saved encrypted.
fn simkl_pin_link(st: &Shared, weak: &Weak<AppWindow>) {
    // save whatever client id is currently typed before linking
    if let Some(ui) = weak.upgrade() {
        let typed = ui.get_simkl_key().trim().to_string();
        if !typed.is_empty() {
            let mut s = lock(st);
            s.keys.insert("simkl".to_string(), typed);
            s.persist();
        }
    }
    let (pool, client_id) = {
        let s = lock(st);
        (
            s.pools.net.clone(),
            s.keys.get("simkl").cloned().unwrap_or_default(),
        )
    };
    if client_id.is_empty() {
        lock(st).simkl_line =
            "يُدخل معرّف عميل Simkl أولًا (من إعدادات المطوّر في حساب Simkl)".to_string();
        set_tracker_lines(st, weak);
        return;
    }
    lock(st).simkl_line = "يُطلب رمز PIN من Simkl…".to_string();
    set_tracker_lines(st, weak);
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let pin = match trackers::simkl_pin_start(&client_id) {
            Ok(p) => p,
            Err(e) => {
                lock(&st2).simkl_line = format!("تعذّر طلب رمز PIN: {e}");
                set_tracker_lines(&st2, &weak2);
                return;
            }
        };
        lock(&st2).simkl_line = format!(
            "يُدخل الرمز {} في {} ويُعتمد — يُنتظر الاعتماد…",
            pin.user_code, pin.verification_url
        );
        set_tracker_lines(&st2, &weak2);
        let deadline = std::time::Instant::now()
            + std::time::Duration::from_secs(pin.expires_in.min(900));
        loop {
            std::thread::sleep(std::time::Duration::from_secs(pin.interval));
            if std::time::Instant::now() > deadline {
                lock(&st2).simkl_line =
                    "انتهت صلاحية رمز PIN دون اعتماد — يُطلب رمز جديد".to_string();
                set_tracker_lines(&st2, &weak2);
                return;
            }
            match trackers::simkl_pin_poll(&client_id, &pin.user_code) {
                Ok(Some(token)) => {
                    {
                        let mut s = lock(&st2);
                        s.keys.insert("simkl_token".to_string(), token);
                        s.persist();
                        s.log("simkl linked via PIN");
                        s.simkl_line = "رُبط Simkl — تُسحب المكتبة…".to_string();
                    }
                    set_tracker_lines(&st2, &weak2);
                    sync_trackers(&st2, &weak2);
                    return;
                }
                Ok(None) => continue,
                Err(e) => {
                    lock(&st2).simkl_line = format!("تعذّر إتمام ربط Simkl: {e}");
                    set_tracker_lines(&st2, &weak2);
                    return;
                }
            }
        }
    });
}


fn person_key(p: &PersonRef) -> String {
    if p.id != 0 {
        format!("person:{}", p.id)
    } else {
        format!("person-name:{}", p.name)
    }
}

fn company_key(c: &CompanyRef) -> String {
    if c.id != 0 {
        format!("{}:{}", c.kind, c.id)
    } else {
        format!("{}-name:{}", c.kind, c.name)
    }
}

/// Name-only people/companies from addon meta (no TMDB key, or the
/// credits call failed): chips still open the entity page, which
/// then explains activation or resolves by search.
fn name_people(title: &Title) -> (Vec<PersonRef>, Vec<CompanyRef>) {
    let mut people: Vec<PersonRef> = Vec::new();
    for (names, role) in [
        (&title.director, "إخراج"),
        (&title.writer, "تأليف"),
        (&title.cast, "تمثيل"),
    ] {
        for name in names.iter().take(14) {
            if let Some(e) = people.iter_mut().find(|x| &x.name == name) {
                if !e.role.split(" · ").any(|r| r == role) {
                    e.role = format!("{} · {}", e.role, role);
                }
            } else {
                people.push(PersonRef {
                    name: name.clone(),
                    role: role.to_string(),
                    ..Default::default()
                });
            }
        }
    }
    people.truncate(18);
    (people, title.companies.clone())
}

fn chip_model(
    st: &Shared,
    rows: Vec<(String, String, String, String)>, // key, name, role, image url
    slot: &'static std::thread::LocalKey<RefCell<Option<Rc<VecModel<ChipRow>>>>>,
) -> Rc<VecModel<ChipRow>> {
    let model: Rc<VecModel<ChipRow>> = Rc::new(VecModel::default());
    for (key, name, role, _) in &rows {
        model.push(ChipRow {
            key: key.clone().into(),
            name: name.clone().into(),
            role: role.clone().into(),
            photo: Image::default(),
        });
    }
    slot.with(|m| *m.borrow_mut() = Some(model.clone()));
    for (i, (_, _, _, url)) in rows.into_iter().enumerate() {
        if url.is_empty() {
            continue;
        }
        load_image(st, url, 240, 240, move |img| {
            slot.with(|m| {
                if let Some(model) = m.borrow().as_ref() {
                    if let Some(mut c) = model.row_data(i) {
                        c.photo = img;
                        model.set_row_data(i, c);
                    }
                }
            });
        });
    }
    model
}

fn render_people(
    st: &Shared,
    weak: &Weak<AppWindow>,
    people: Vec<PersonRef>,
    companies: Vec<CompanyRef>,
    note: String,
) {
    {
        let mut s = lock(st);
        s.current_people = people.clone();
        s.current_companies = companies.clone();
    }
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let people_rows: Vec<(String, String, String, String)> = people
            .iter()
            .map(|p| (person_key(p), p.name.clone(), p.role.clone(), p.photo.clone()))
            .collect();
        ui.set_t_people(ModelRc::from(chip_model(&st2, people_rows, &PEOPLE_MODEL)));
        let company_rows: Vec<(String, String, String, String)> = companies
            .iter()
            .map(|c| {
                (
                    company_key(c),
                    c.name.clone(),
                    if c.kind == "network" {
                        "شبكة عرض".to_string()
                    } else {
                        "شركة إنتاج".to_string()
                    },
                    c.logo.clone(),
                )
            })
            .collect();
        ui.set_t_companies(ModelRc::from(chip_model(
            &st2,
            company_rows,
            &COMPANIES_MODEL,
        )));
        ui.set_t_people_note(note.into());
    });
}

fn card_model(
    st: &Shared,
    titles: Vec<Title>,
    slot: &'static std::thread::LocalKey<RefCell<Option<Rc<VecModel<Card>>>>>,
) -> Rc<VecModel<Card>> {
    let model: Rc<VecModel<Card>> = Rc::new(VecModel::default());
    for t in &titles {
        model.push(card(t));
    }
    slot.with(|m| *m.borrow_mut() = Some(model.clone()));
    for (i, t) in titles.into_iter().enumerate() {
        if t.poster.is_empty() {
            continue;
        }
        load_image(st, t.poster.clone(), 336, 504, move |img| {
            slot.with(|m| {
                if let Some(model) = m.borrow().as_ref() {
                    if let Some(mut c) = model.row_data(i) {
                        c.poster = img;
                        model.set_row_data(i, c);
                    }
                }
            });
        });
    }
    model
}

/// Render a fetched person/company page (phase D).
fn render_entity(st: &Shared, weak: &Weak<AppWindow>, page: EntityPage) {
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        ui.set_e_name(page.name.clone().into());
        ui.set_e_kind(
            match page.kind.as_str() {
                "person" => "صفحة شخص",
                "network" => "صفحة شبكة عرض",
                _ => "صفحة شركة",
            }
            .into(),
        );
        ui.set_e_meta(page.meta_line.clone().into());
        ui.set_e_stats(page.stats_line.clone().into());
        ui.set_e_bio(
            if page.bio.is_empty() {
                "لا نبذة متاحة في TMDB بعد.".to_string()
            } else {
                page.bio.clone()
            }
            .into(),
        );
        ui.set_e_note(page.note.clone().into());
        ui.set_e_logo(page.kind != "person");
        ui.set_e_needs_key(false);
        ui.set_e_image(Image::default());
        if !page.image.is_empty() {
            let weak3 = weak2.clone();
            load_image(&st2, page.image.clone(), 500, 750, move |img| {
                if let Some(ui) = weak3.upgrade() {
                    ui.set_e_image(img);
                }
            });
        }
        let famous: Vec<Title> = tmdb::famous(&page.works, 18)
            .into_iter()
            .map(|w| w.title)
            .collect();
        ui.set_e_works(ModelRc::from(card_model(&st2, famous, &E_WORKS_MODEL)));
        let gems: Vec<Title> = tmdb::gems(&page.works, 10)
            .into_iter()
            .map(|w| w.title)
            .collect();
        ui.set_e_gems(ModelRc::from(card_model(&st2, gems, &E_GEMS_MODEL)));
        let collab_rows: Vec<(String, String, String, String)> = page
            .collaborators
            .iter()
            .map(|(p, n)| {
                (
                    person_key(p),
                    p.name.clone(),
                    format!("{} · أعمال مشتركة: {}", p.role, n),
                    p.photo.clone(),
                )
            })
            .collect();
        ui.set_e_collabs(ModelRc::from(chip_model(
            &st2,
            collab_rows,
            &E_COLLABS_MODEL,
        )));
        let genres: Rc<VecModel<GenreBar>> = Rc::new(VecModel::default());
        for (label, frac, count) in &page.genre_bars {
            genres.push(GenreBar {
                label: label.clone().into(),
                frac: *frac,
                count: format!("{count} عملًا").into(),
            });
        }
        ui.set_e_genres(ModelRc::from(genres));
        let timeline: Rc<VecModel<TimelineRow>> = Rc::new(VecModel::default());
        for w in tmdb::timeline(&page.works, 80) {
            let mut detail = w.title.name.clone();
            if !w.role.is_empty() {
                detail = format!("{detail} — {}", w.role);
            }
            if w.votes >= 10 {
                detail = format!("{detail} · ◉ {:.1}", w.rating_f);
            }
            timeline.push(TimelineRow {
                id: w.title.id.clone().into(),
                typ: w.title.typ.clone().into(),
                year: if w.year_num > 0 {
                    w.year_num.to_string()
                } else {
                    "—".to_string()
                }
                .into(),
                detail: detail.into(),
            });
        }
        ui.set_e_timeline(ModelRc::from(timeline));
        ui.set_busy(false);
    });
}

/// Open a person/company page from a chip key:
/// person:{id} | person-name:{name} | company:{id} | network:{id} |
/// company-name:{name}. Without a TMDB key the page is an honest
/// activation state, never a fabricated profile.
fn open_entity(st: &Shared, weak: &Weak<AppWindow>, key: String, from_page: i32) {
    let (kind, id, name) = if let Some(rest) = key.strip_prefix("person-name:") {
        ("person".to_string(), 0, rest.to_string())
    } else if let Some(rest) = key.strip_prefix("company-name:") {
        ("company".to_string(), 0, rest.to_string())
    } else if let Some(rest) = key.strip_prefix("network-name:") {
        ("network".to_string(), 0, rest.to_string())
    } else if let Some((k, rest)) = key.split_once(':') {
        let id: i64 = rest.parse().unwrap_or(0);
        let name = {
            let s = lock(st);
            s.current_people
                .iter()
                .find(|p| p.id == id && k == "person")
                .map(|p| p.name.clone())
                .or_else(|| {
                    s.current_companies
                        .iter()
                        .find(|c| c.id == id && c.kind == k)
                        .map(|c| c.name.clone())
                })
                .or_else(|| {
                    s.entity.as_ref().and_then(|e| {
                        e.collaborators
                            .iter()
                            .find(|(p, _)| p.id == id)
                            .map(|(p, _)| p.name.clone())
                    })
                })
                .unwrap_or_default()
        };
        (k.to_string(), id, name)
    } else {
        return;
    };
    let tmdb_key = {
        let mut s = lock(st);
        s.back_stack.push(from_page);
        s.entity_generation += 1;
        s.keys.get("tmdb").cloned().unwrap_or_default()
    };
    let gen = lock(st).entity_generation;
    let kind_label = match kind.as_str() {
        "person" => "صفحة شخص",
        "network" => "صفحة شبكة عرض",
        _ => "صفحة شركة",
    };
    let weak2 = weak.clone();
    let name2 = name.clone();
    let is_logo = kind != "person";
    let needs_key = tmdb_key.is_empty();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            ui.set_e_name(name2.into());
            ui.set_e_kind(kind_label.into());
            ui.set_e_meta(SharedString::default());
            ui.set_e_stats(SharedString::default());
            ui.set_e_bio(SharedString::default());
            ui.set_e_image(Image::default());
            ui.set_e_logo(is_logo);
            ui.set_e_works(ModelRc::from(Rc::new(VecModel::<Card>::default())));
            ui.set_e_gems(ModelRc::from(Rc::new(VecModel::<Card>::default())));
            ui.set_e_collabs(ModelRc::from(Rc::new(VecModel::<ChipRow>::default())));
            ui.set_e_genres(ModelRc::from(Rc::new(VecModel::<GenreBar>::default())));
            ui.set_e_timeline(ModelRc::from(Rc::new(VecModel::<TimelineRow>::default())));
            if needs_key {
                ui.set_e_needs_key(true);
                ui.set_e_note(
                    "تُبنى صفحات الأشخاص والشركات من بيانات TMDB الحقيقية: النبذة والمسيرة والأعمال والجواهر المخفية وأفضل المتعاونين. يُدخل مفتاح TMDB داخل التطبيق من «المفاتيح والحسابات» في الإعدادات لتفعيلها، ويُحفظ مشفّرًا بمخزن مفاتيح الجهاز. لا تُعرض صفحة وهمية قبل التفعيل."
                        .into(),
                );
                ui.set_busy(false);
            } else {
                ui.set_e_needs_key(false);
                ui.set_e_note("تُجلب البيانات من TMDB…".into());
                ui.set_busy(true);
            }
            ui.set_page(12);
        }
    });
    if tmdb_key.is_empty() {
        return;
    }
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak3 = weak.clone();
    pool.submit(move || {
        let resolved = if id != 0 {
            Some(id)
        } else {
            tmdb::search_entity(&tmdb_key, &kind, &name)
        };
        let result = match resolved {
            Some(id) => tmdb::entity_page(&tmdb_key, &kind, id),
            None => Err(format!("لا نتيجة مطابقة في TMDB للاسم: {name}")),
        };
        if lock(&st2).entity_generation != gen {
            return; // superseded by a newer entity page
        }
        match result {
            Ok(page) => {
                {
                    let mut s = lock(&st2);
                    for w in &page.works {
                        s.titles
                            .entry(format!("{}:{}", w.title.typ, w.title.id))
                            .or_insert_with(|| w.title.clone());
                    }
                    s.log(format!(
                        "entity page: {} {} works {}",
                        page.kind,
                        page.name,
                        page.works.len()
                    ));
                    s.entity = Some(page.clone());
                }
                render_entity(&st2, &weak3, page);
            }
            Err(e) => {
                lock(&st2).log(format!("entity page failed: {e}"));
                let weak4 = weak3.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak4.upgrade() {
                        ui.set_e_note(
                            format!("تعذّر جلب الصفحة من TMDB: {e} — يُعاد النقر للمحاولة")
                                .into(),
                        );
                        ui.set_busy(false);
                    }
                });
            }
        }
    });
}

/// Facts already known from addon meta, shown under «عن العمل»
/// before/without TMDB enrichment. Real fields only.
fn meta_facts(title: &Title) -> Vec<(String, String)> {
    let mut facts: Vec<(String, String)> = Vec::new();
    let kind = match title.typ.as_str() {
        "movie" => "فيلم",
        "series" => "مسلسل",
        "anime" => "أنمي",
        _ => "",
    };
    if !kind.is_empty() {
        facts.push(("النوع".to_string(), kind.to_string()));
    }
    if !title.year.is_empty() {
        facts.push(("سنة الإصدار".to_string(), title.year.clone()));
    }
    if !title.rating.is_empty() {
        facts.push(("التقييم".to_string(), title.rating.clone()));
    }
    if !title.genres.is_empty() {
        facts.push(("الأنواع".to_string(), title.genres.join(" · ")));
    }
    if !title.addon.is_empty() {
        facts.push(("مصدر البيانات".to_string(), title.addon.clone()));
    }
    facts
}

fn facts_model(facts: &[(String, String)]) -> Rc<VecModel<SourceRow>> {
    let model: Rc<VecModel<SourceRow>> = Rc::new(VecModel::default());
    for (label, detail) in facts {
        model.push(SourceRow {
            label: label.clone().into(),
            detail: detail.clone().into(),
            dim: false,
        });
    }
    model
}

/// Render collection / facts / providers for the current title.
fn render_extras(
    st: &Shared,
    weak: &Weak<AppWindow>,
    extras: crate::data::TitleExtras,
    current_id: String,
) {
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        ui.set_t_collection_name(extras.collection_name.clone().into());
        let mut cards: Vec<Title> = extras.collection.clone();
        for t in &mut cards {
            if t.id == current_id {
                t.name = format!("{} — العمل الحالي", t.name);
            }
        }
        ui.set_t_collection(ModelRc::from(card_model(&st2, cards, &COLLECTION_MODEL)));
        ui.set_t_facts(ModelRc::from(facts_model(&extras.facts)));
        ui.set_t_facts_note(extras.note.clone().into());
        let provider_rows: Vec<(String, String, String, String)> = extras
            .providers
            .iter()
            .map(|p| (p.id.to_string(), p.name.clone(), p.kinds.clone(), p.logo.clone()))
            .collect();
        ui.set_t_providers(ModelRc::from(chip_model(
            &st2,
            provider_rows,
            &PROVIDERS_MODEL,
        )));
        ui.set_t_providers_note(extras.providers_note.clone().into());
    });
}

/// Taste board from the user's real library + continue-watching +
/// watched titles, enriched from richer known copies. Computed off
/// the UI thread; only the finished models cross over.
fn render_taste(st: &Shared, weak: &Weak<AppWindow>) {
    let (titles, watched) = {
        let s = lock(st);
        let mut all: Vec<Title> = s.library.clone();
        if let Some(row) = s.rows.first().filter(|r| r.title == "متابعة المشاهدة") {
            all.extend(row.titles.iter().cloned());
        }
        for key in &s.watched {
            if let Some(t) = s.titles.get(key) {
                all.push(t.clone());
            }
        }
        for t in &mut all {
            if let Some(rich) = s.titles.get(&format!("{}:{}", t.typ, t.id)) {
                taste::enrich(t, rich);
            }
        }
        (taste::dedupe(all), s.watched.len())
    };
    let board = taste::board(&titles, watched);
    {
        let mut s = lock(st);
        s.taste_line = if board.total == 0 {
            "لوحة الذوق: لا أعمال في العيّنة بعد".to_string()
        } else {
            format!("لوحة الذوق: {}", board.summary)
        };
    }
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model = |bars: &[(String, f32, usize)]| {
            let m: Rc<VecModel<GenreBar>> = Rc::new(VecModel::default());
            for (label, frac, count) in bars {
                m.push(GenreBar {
                    label: label.clone().into(),
                    frac: *frac,
                    count: format!("{count} عملًا").into(),
                });
            }
            ModelRc::from(m)
        };
        ui.set_taste_summary(board.summary.clone().into());
        ui.set_taste_note(board.note.clone().into());
        ui.set_taste_genres(model(&board.genres));
        ui.set_taste_decades(model(&board.decades));
        ui.set_taste_ratings(model(&board.ratings));
    });
}

/// Fill missing genres/year/rating of library titles from TMDB
/// (owner's in-app key, capped fan-out, each title attempted once
/// per session), then recompute the taste board. Without a key the
/// board simply states its coverage honestly.
fn enrich_taste(st: &Shared, weak: &Weak<AppWindow>) {
    let (pool, key, candidates) = {
        let mut s = lock(st);
        let key = s.keys.get("tmdb").cloned().unwrap_or_default();
        if key.is_empty() {
            return;
        }
        let mut candidates: Vec<Title> = Vec::new();
        for t in &s.library {
            let k = format!("{}:{}", t.typ, t.id);
            let resolvable =
                t.tmdb_id != 0 || t.id.starts_with("tmdb:") || t.id.starts_with("tt");
            if t.genres.is_empty() && resolvable && !s.taste_attempted.contains(&k) {
                candidates.push(t.clone());
            }
            if candidates.len() >= 60 {
                break;
            }
        }
        for t in &candidates {
            s.taste_attempted.insert(format!("{}:{}", t.typ, t.id));
        }
        (s.pools.net.clone(), key, candidates)
    };
    if candidates.is_empty() {
        return;
    }
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let results = parallel_map(candidates, 6, |t| {
            let info = tmdb::title_genre_info(&key, &t);
            (t, info)
        });
        let mut filled = 0usize;
        {
            let mut s = lock(&st2);
            for (t, info) in results {
                let Some((genres, year, rating)) = info else { continue };
                filled += 1;
                for slot in s
                    .library
                    .iter_mut()
                    .filter(|x| x.id == t.id && x.typ == t.typ)
                {
                    if slot.genres.is_empty() {
                        slot.genres = genres.clone();
                    }
                    if slot.year.is_empty() {
                        slot.year = year.clone();
                    }
                    if slot.rating.is_empty() {
                        slot.rating = rating.clone();
                    }
                }
                let entry = s
                    .titles
                    .entry(format!("{}:{}", t.typ, t.id))
                    .or_insert_with(|| t.clone());
                if entry.genres.is_empty() {
                    entry.genres = genres;
                }
                if entry.year.is_empty() {
                    entry.year = year;
                }
                if entry.rating.is_empty() {
                    entry.rating = rating;
                }
            }
            s.log(format!("taste enrichment: {filled} titles from TMDB"));
        }
        render_taste(&st2, &weak2);
    });
}

fn open_title(st: &Shared, weak: &Weak<AppWindow>, id: String, typ: String) {
    let title = {
        let s = lock(st);
        s.titles
            .get(&format!("{typ}:{id}"))
            .cloned()
            .unwrap_or(Title {
                id: id.clone(),
                typ: typ.clone(),
                ..Default::default()
            })
    };
    {
        let mut s = lock(st);
        s.current = Some(title.clone());
        s.current_video = id.clone();
        s.episodes.clear();
        s.sources.clear();
        s.visible_sources.clear();
        s.source_filter = 0;
        s.music.clear();
    }
    let weak2 = weak.clone();
    let t2 = title.clone();
    let st_img = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            ui.set_t_name(t2.name.clone().into());
            ui.set_t_is_series(t2.typ == "series" || t2.typ == "anime");
            ui.set_t_alerts(!lock(&st_img).alerts_muted.contains(&format!("{}:{}", t2.typ, t2.id)));
            ui.set_t_in_library(lock(&st_img).library.iter().any(|x| x.id == t2.id && x.typ == t2.typ));
            ui.set_t_watched(lock(&st_img).watched.contains(&format!("{}:{}", t2.typ, t2.id)));
            ui.set_t_meta(t2.meta_line().into());
            ui.set_t_overview(t2.overview.clone().into());
            ui.set_episodes(ModelRc::from(Rc::new(VecModel::<UiEpisode>::default())));
            ui.set_sources(ModelRc::from(Rc::new(VecModel::<SourceRow>::default())));
            ui.set_source_addons(ModelRc::from(Rc::new(VecModel::<SourceRow>::default())));
            ui.set_source_filter(0);
            ui.set_t_people(ModelRc::from(Rc::new(VecModel::<ChipRow>::default())));
            ui.set_t_companies(ModelRc::from(Rc::new(VecModel::<ChipRow>::default())));
            ui.set_t_people_note("تُجلب بيانات الطاقم والشركات…".into());
            ui.set_t_music(ModelRc::from(Rc::new(VecModel::<MusicRow>::default())));
            ui.set_t_music_note("".into());
            ui.set_t_collection_name(SharedString::default());
            ui.set_t_collection(ModelRc::from(Rc::new(VecModel::<Card>::default())));
            ui.set_t_facts(ModelRc::from(facts_model(&meta_facts(&t2))));
            ui.set_t_facts_note(
                "تُجلب حقائق العمل وسلسلته وموفرو مشاهدته من TMDB…".into(),
            );
            ui.set_t_providers(ModelRc::from(Rc::new(VecModel::<ChipRow>::default())));
            ui.set_t_providers_note("تُجلب بيانات «أين يُعرض» للسعودية…".into());
            ui.set_sources_note("تُسحب المصادر من السيرفر والإضافات عند فتح صفحة المصادر".into());
            ui.set_page(8);
            ui.set_busy(true);
        }
    });
    if !title.background.is_empty() {
        let weak3 = weak.clone();
        load_image(st, title.background.clone(), 1280, 720, move |img| {
            if let Some(ui) = weak3.upgrade() {
                ui.set_t_backdrop(img);
            }
        });
    }
    let _ = st_img;
    // meta + sources on network pool
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak4 = weak.clone();
    pool.submit(move || {
        let addons = lock(&st2).addons.clone();
        let mut title = title;
        let episodes = addons::meta(&addons, &mut title);
        let video_id = if episodes.is_empty() {
            title.id.clone()
        } else {
            episodes[0].id.clone()
        };
        {
            let mut s = lock(&st2);
            s.current = Some(title.clone());
            s.episodes = episodes.clone();
            s.current_video = video_id.clone();
        }
        // Sources are NOT fetched on the title page (owner order
        // 2026-12-21): pressing play opens the dedicated sources
        // page, and only entering it pulls from the server and
        // every stream addon, as Mawj/Nuvio do.
        let _ = &video_id;
        // people & companies: TMDB credits with the in-app key
        // (ids + photos + logos), else name-only chips from addon
        // meta with an honest activation note.
        {
            let tmdb_key = lock(&st2).keys.get("tmdb").cloned().unwrap_or_default();
            let (people, companies, note) = if tmdb_key.is_empty() {
                let (p, c) = name_people(&title);
                let note = if p.is_empty() && c.is_empty() {
                    "لا طاقم ولا شركات في بيانات الإضافات لهذا العمل — تُفعَّل صفحات الأشخاص والشركات بمفتاح TMDB من الإعدادات".to_string()
                } else {
                    "يُنقر الاسم لفتح صفحته — تُفعَّل النبذة والمسيرة والأعمال بمفتاح TMDB من «المفاتيح والحسابات»".to_string()
                };
                (p, c, note)
            } else {
                match tmdb::title_credits(&tmdb_key, &title) {
                    Ok((p, c)) if !p.is_empty() || !c.is_empty() => {
                        (p, c, "يُنقر اسم الشخص أو الشركة لفتح صفحته الكاملة".to_string())
                    }
                    Ok(_) => {
                        let (p, c) = name_people(&title);
                        (p, c, "لا طاقم ولا شركات لهذا العمل في TMDB بعد".to_string())
                    }
                    Err(e) => {
                        lock(&st2).log(format!("title credits failed: {e}"));
                        let (p, c) = name_people(&title);
                        (
                            p,
                            c,
                            "تعذّر جلب طاقم TMDB — تُعرض الأسماء من بيانات الإضافات، ويُنقر الاسم للمحاولة".to_string(),
                        )
                    }
                }
            };
            let still_current = lock(&st2)
                .current
                .as_ref()
                .is_some_and(|t| t.id == title.id && t.typ == title.typ);
            if still_current {
                render_people(&st2, &weak4, people, companies, note);
            }
        }
        // work music: soundtrack / opening / ending of this work only,
        // precise original-name+year+type match; no match = hidden.
        {
            let tmdb_key = lock(&st2).keys.get("tmdb").cloned().unwrap_or_default();
            let (tracks, note) = music::work_music(&title, &tmdb_key);
            let still_current = lock(&st2)
                .current
                .as_ref()
                .is_some_and(|t| t.id == title.id && t.typ == title.typ);
            if still_current && !tracks.is_empty() {
                lock(&st2).log(format!(
                    "work music: {} tracks from {}",
                    tracks.len(),
                    tracks[0].source
                ));
                render_music(&st2, &weak4, tracks, note);
            }
        }
        // phase D rest: collection, verified facts, Saudi watch
        // providers — TMDB with the owner's in-app key only. Without
        // a key the meta facts stay and both notes say how to enable.
        {
            let tmdb_key = lock(&st2).keys.get("tmdb").cloned().unwrap_or_default();
            let still_current = lock(&st2)
                .current
                .as_ref()
                .is_some_and(|t| t.id == title.id && t.typ == title.typ);
            if still_current {
                if tmdb_key.is_empty() {
                    let facts = meta_facts(&title);
                    let weak6 = weak4.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak6.upgrade() {
                            ui.set_t_facts(ModelRc::from(facts_model(&facts)));
                            ui.set_t_facts_note(
                                "الحقائق أعلاه من بيانات الإضافات — تُستكمل الميزانية والإيرادات والشركات والسلسلة بمفتاح TMDB من «المفاتيح والحسابات» في الإعدادات، ويُحفظ مشفّرًا بمخزن مفاتيح الجهاز"
                                    .into(),
                            );
                            ui.set_t_providers_note(
                                "تُعرض موفرو المشاهدة في السعودية (بيانات JustWatch عبر TMDB) بعد إدخال مفتاح TMDB داخل التطبيق من «المفاتيح والحسابات»"
                                    .into(),
                            );
                        }
                    });
                } else {
                    match tmdb::title_extras(&tmdb_key, &title) {
                        Ok(mut extras) => {
                            if extras.facts.is_empty() {
                                extras.facts = meta_facts(&title);
                            }
                            {
                                let mut s = lock(&st2);
                                for t in &extras.collection {
                                    s.titles
                                        .entry(format!("{}:{}", t.typ, t.id))
                                        .or_insert_with(|| t.clone());
                                }
                                s.extras_line = format!(
                                    "آخر «عن العمل»: {} حقيقة، سلسلة {} جزءًا، {} موفر مشاهدة في السعودية",
                                    extras.facts.len(),
                                    extras.collection.len(),
                                    extras.providers.len()
                                );
                                s.log(format!(
                                    "title extras: facts {} collection {} providers {}",
                                    extras.facts.len(),
                                    extras.collection.len(),
                                    extras.providers.len()
                                ));
                            }
                            render_extras(&st2, &weak4, extras, title.id.clone());
                        }
                        Err(e) => {
                            lock(&st2).log(format!("title extras failed: {e}"));
                            let facts = meta_facts(&title);
                            let weak6 = weak4.clone();
                            let _ = slint::invoke_from_event_loop(move || {
                                if let Some(ui) = weak6.upgrade() {
                                    ui.set_t_facts(ModelRc::from(facts_model(&facts)));
                                    ui.set_t_facts_note(
                                        format!(
                                            "تعذّر جلب حقائق TMDB وسلسلة العمل: {e} — تُعرض حقائق بيانات الإضافات"
                                        )
                                        .into(),
                                    );
                                    ui.set_t_providers_note(
                                        "تعذّر جلب موفري المشاهدة من TMDB (بيانات JustWatch) — يُعاد فتح العمل للمحاولة"
                                            .into(),
                                    );
                                }
                            });
                        }
                    }
                }
            }
        }
        // related: search first genre across addons
        if let Some(genre) = title.genres.first().cloned() {
            let serving: Vec<addons::Addon> = lock(&st2).addons.clone();
            let results = parallel_map(serving, 6, |a| addons::search_in(&a, &genre));
            let mut related: Vec<Title> = Vec::new();
            for list in results {
                for t in list {
                    if t.typ == title.typ && t.id != title.id
                        && !related.iter().any(|x: &Title| x.id == t.id) {
                        related.push(t);
                    }
                }
            }
            related.truncate(18);
            {
                let mut s = lock(&st2);
                for t in &related {
                    s.titles.insert(format!("{}:{}", t.typ, t.id), t.clone());
                }
                s.related = related.clone();
            }
            let weak6 = weak4.clone();
            let st3 = st2.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak6.upgrade() {
                    let model: Rc<VecModel<Card>> = Rc::new(VecModel::default());
                    for t in &related {
                        model.push(card(t));
                    }
                    ui.set_related(ModelRc::from(model));
                    for (i, t) in related.iter().enumerate() {
                        if t.poster.is_empty() { continue; }
                        let weak7 = weak6.clone();
                        load_image(&st3, t.poster.clone(), 240, 360, move |img| {
                            if let Some(ui) = weak7.upgrade() {
                                let m = ui.get_related();
                                if let Some(mut card) = m.row_data(i) {
                                    card.poster = img;
                                    m.set_row_data(i, card);
                                }
                            }
                        });
                    }
                }
            });
        }
        let weak5 = weak4.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak5.upgrade() {
                ui.set_t_name(title.name.clone().into());
                ui.set_t_meta(title.meta_line().into());
                ui.set_t_overview(title.overview.clone().into());
                let model: Rc<VecModel<UiEpisode>> = Rc::new(VecModel::default());
                for e in &episodes {
                    model.push(UiEpisode {
                        id: e.id.clone().into(),
                        label: e.label.clone().into(),
                        meta: e.meta.clone().into(),
                    });
                }
                ui.set_episodes(ModelRc::from(model));
            }
        });
    });
}

fn sync_source_rows(model: &Rc<VecModel<SourceRow>>, rows: &[(String, String, bool)]) {
    for (i, (label, detail, dim)) in rows.iter().enumerate() {
        let row = SourceRow {
            label: label.clone().into(),
            detail: detail.clone().into(),
            dim: *dim,
        };
        if i < model.row_count() {
            if model.row_data(i).map(|r| (r.label.to_string(), r.detail.to_string(), r.dim))
                != Some((label.clone(), detail.clone(), *dim))
            {
                model.set_row_data(i, row);
            }
        } else {
            model.push(row);
        }
    }
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
}

fn render_sources(st: &Shared, weak: &Weak<AppWindow>) {
    let (rows, note) = {
        let mut s = lock(st);
        let filter = s.source_filter;
        let addon_filter = s.source_addon_filter.clone();
        s.visible_sources = s
            .sources
            .iter()
            .enumerate()
            .filter(|(_, src)| addon_filter.is_empty() || src.addon == addon_filter)
            .filter(|(_, src)| match filter {
                1 => src.quality == "4K",
                2 => src.quality == "1080p",
                3 => src.arabic,
                4 => src.instant,
                _ => true,
            })
            .map(|(i, _)| i)
            .collect();
        let rows: Vec<(String, String, bool)> = s
            .visible_sources
            .iter()
            .map(|&i| {
                (
                    s.sources[i].label.clone(),
                    s.sources[i].detail.clone(),
                    !s.sources[i].unplayable_reason.is_empty(),
                )
            })
            .collect();
        let note = if rows.is_empty() && !s.sources.is_empty() {
            "لا مصادر تطابق المرشح الحالي — يُختار «الكل» لعرض الجميع".to_string()
        } else {
            s.sources_note.clone()
        };
        (rows, note)
    };
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            // Persistent model updated in place: rebuilding the
            // whole list on every addon answer is the deviation
            // Claude flagged; only changed rows move.
            let model = SOURCES_MODEL.with(|m| {
                let mut slot = m.borrow_mut();
                if slot.is_none() {
                    let model: Rc<VecModel<SourceRow>> = Rc::new(VecModel::default());
                    ui.set_sources(ModelRc::from(model.clone()));
                    *slot = Some(model);
                }
                slot.clone().unwrap()
            });
            sync_source_rows(&model, &rows);
            ui.set_sources_note(note.into());
            ui.set_busy(false);
        }
    });
}

/// Addon rows pulled from the Nuvio server, manifests NOT yet
/// read: the sources page publishes every account addon by name
/// the moment rows land, then each addon's manifest+streams
/// pipeline answers on its own (Claude prompt: a group appears
/// as soon as its addon answers, never wait for the slowest).
/// The old flow read ALL manifests first (6 workers, 25s timeout,
/// one retry each) and only then asked for streams, so on the
/// owner's 17-addon account nothing appeared group by group and
/// slow manifests read as «بعضها» missing.
struct AddonPull {
    note: String,
    /// (account label, url, from_account)
    fetch: Vec<(String, String, bool)>,
    /// (label, reason) disabled/duplicate/invalid, announced
    announced: Vec<(String, String)>,
    account_count: usize,
}

fn pull_addon_rows(st: &Shared) -> AddonPull {
    let (session, addons_pid, manual) = {
        let s = lock(st);
        (
            s.session.clone(),
            s.addons_profile_id,
            s.keys.get("manual_addons").cloned().unwrap_or_default(),
        )
    };
    let mut fetch: Vec<(String, String, bool)> = Vec::new();
    for u in manual.lines() {
        let u = u.trim().to_string();
        if u.starts_with("http") && !fetch.iter().any(|(_, x, _)| x == &u) {
            fetch.push(("إضافة يدوية".to_string(), u, false));
        }
    }
    let Some(sess) = session else {
        return AddonPull {
            note: "دون حساب — تُقرأ الإضافات اليدوية فقط، ويُسجَّل الدخول إلى Nuvio لسحب إضافات الحساب من السيرفر".to_string(),
            fetch,
            announced: Vec::new(),
            account_count: 0,
        };
    };
    let mut sess = sess;
    if sess.expiring_soon() {
        if let Ok(ns) = nuvio::refresh(&sess) {
            sess = ns;
            let mut s = lock(st);
            s.session = Some(sess.clone());
            s.persist();
        }
    }
    let rows = match nuvio::account_addons_profile(&sess, addons_pid) {
        Ok(rows) => rows,
        Err(e) if e.starts_with("401") || e.starts_with("403") => {
            match nuvio::refresh(&sess).and_then(|ns| {
                let rows = nuvio::account_addons_profile(&ns, addons_pid)?;
                let mut s = lock(st);
                s.session = Some(ns);
                s.persist();
                Ok(rows)
            }) {
                Ok(rows) => rows,
                Err(e2) => {
                    lock(st).log(format!("sources server pull failed after refresh: {e2}"));
                    return AddonPull {
                        note: format!("تعذّر سحب الإضافات من سيرفر Nuvio بعد تجديد الجلسة: {e2} — تُستخدم آخر قراءة ناجحة"),
                        fetch: cached_fetch(st, fetch),
                        announced: Vec::new(),
                        account_count: 0,
                    };
                }
            }
        }
        Err(e) => {
            lock(st).log(format!("sources server pull failed: {e}"));
            return AddonPull {
                note: format!("تعذّر سحب الإضافات من سيرفر Nuvio: {e} — تُستخدم آخر قراءة ناجحة"),
                fetch: cached_fetch(st, fetch),
                announced: Vec::new(),
                account_count: 0,
            };
        }
    };
    let account_count = rows.len();
    let mut announced: Vec<(String, String)> = Vec::new();
    let (mut disabled, mut duplicates) = (0usize, 0usize);
    let mut account_fetch: Vec<(String, String, bool)> = Vec::new();
    for r in &rows {
        let label = if r.name.trim().is_empty() {
            r.url.split('/').nth(2).unwrap_or("إضافة").to_string()
        } else {
            r.name.clone()
        };
        if !r.enabled {
            disabled += 1;
            announced.push((label, "معطّلة في الحساب".to_string()));
            continue;
        }
        if !r.url.starts_with("http") {
            announced.push((label, "رابط غير صالح في الحساب".to_string()));
            continue;
        }
        if account_fetch.iter().any(|(_, u, _)| u == &r.url) {
            duplicates += 1;
            announced.push((label, "مكررة الرابط في الحساب".to_string()));
            continue;
        }
        account_fetch.push((label, r.url.clone(), true));
    }
    let mut parts: Vec<String> = Vec::new();
    if disabled > 0 {
        parts.push(format!("معطّلة {disabled}"));
    }
    if duplicates > 0 {
        parts.push(format!("مكررة {duplicates}"));
    }
    let note = format!(
        "سُحبت الإضافات من سيرفر Nuvio: {} إضافة مفعّلة من {account_count} في الحساب{} — تُسأل كلها الآن",
        account_fetch.len(),
        if parts.is_empty() {
            String::new()
        } else {
            format!(" — {}", parts.join(" · "))
        }
    );
    lock(st).log(format!(
        "sources server pull: account {account_count}, {} enabled, {disabled} disabled, {duplicates} duplicate",
        account_fetch.len()
    ));
    account_fetch.extend(fetch);
    AddonPull {
        note,
        fetch: account_fetch,
        announced,
        account_count,
    }
}

/// Last good account read, announced as such, when the server
/// pull itself fails — never a silent zero.
fn cached_fetch(st: &Shared, mut fetch: Vec<(String, String, bool)>) -> Vec<(String, String, bool)> {
    for a in lock(st).addons.clone() {
        let u = if a.query.is_empty() {
            format!("{}/manifest.json", a.base)
        } else {
            format!("{}/manifest.json?{}", a.base, a.query)
        };
        if !fetch.iter().any(|(_, x, _)| x == &u) {
            fetch.push((a.name.clone(), u, true));
        }
    }
    fetch
}

/// Sources for the current work, pulled only when the dedicated
/// sources page is entered. Per-addon pipeline (manifest ->
/// streams) over 12 workers: each group is published the moment
/// its addon answers. Every account addon is named with its
/// state; no silent count.
fn fetch_sources(st: &Shared, weak: &Weak<AppWindow>, typ: &str, video_id: &str) {
    let pull = pull_addon_rows(st);
    let imdb_id = lock(st)
        .current
        .as_ref()
        .map(|t| t.imdb_id.clone())
        .unwrap_or_default();
    let candidates = addons::stream_candidates(typ, video_id, &imdb_id);
    let total = pull.fetch.len();
    let mut status: Vec<(String, String)> = vec![("سيرفر Nuvio".to_string(), pull.note.clone())];
    for (label, _, _) in &pull.fetch {
        status.push((label.clone(), "تُقرأ…".to_string()));
    }
    for (label, reason) in &pull.announced {
        status.push((label.clone(), reason.clone()));
    }
    if total == 0 {
        status.push((
            "الإضافات".to_string(),
            "لا إضافة مصادر متصلة — يُسجَّل الدخول إلى Nuvio".to_string(),
        ));
    }
    publish_source_status(weak, &status);
    {
        let mut s = lock(st);
        s.sources_note = format!("تُقرأ الإضافات… 0 من {total}");
    }
    render_sources(st, weak);

    // (index, addon if manifest ok, sources, unplayable, status line)
    let (tx, rx) = std::sync::mpsc::channel::<(
        usize,
        Option<addons::Addon>,
        Vec<crate::data::Source>,
        usize,
        String,
    )>();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut sources: Vec<crate::data::Source> = Vec::new();
    let mut unplayable = 0usize;
    let mut stream_asked = 0usize;
    let mut ok_addons: Vec<addons::Addon> = Vec::new();
    std::thread::scope(|scope| {
        for _ in 0..12.min(total.max(1)) {
            let tx = tx.clone();
            let next = &next;
            let fetch = &pull.fetch;
            let candidates = &candidates;
            scope.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some((label, url, _)) = fetch.get(i) else { return };
                let addon = match addons::fetch_manifest(url) {
                    Ok(a) => a,
                    Err(e) => {
                        let _ = tx.send((i, None, Vec::new(), 0, format!("تعذّرت قراءة المانيفست · {e}")));
                        continue;
                    }
                };
                if !addon.has_stream() {
                    let kinds: Vec<&str> =
                        addon.resources.iter().map(|(r, _, _)| r.as_str()).collect();
                    let line = format!("لا تقدّم مصادر — مواردها: {}", kinds.join("، "));
                    let _ = tx.send((i, Some(addon), Vec::new(), 0, line));
                    continue;
                }
                let Some((t, id)) = addons::best_candidate(&addon, candidates) else {
                    let _ = tx.send((i, Some(addon), Vec::new(), 0, "لا معرف عمل للسؤال".to_string()));
                    continue;
                };
                // Mawj supportsStream gate: only addons whose
                // manifest supports this type/id are asked; the
                // rest are announced by name, never silent.
                if !addon.serves("stream", t, id) {
                    let line = "لا تدعم هذا النوع/المعرف في مانيفستها — لم تُسأل".to_string();
                    let _ = tx.send((i, Some(addon), Vec::new(), 0, line));
                    continue;
                }
                let compatible = true;
                let (list, un, err) = addons::streams(&addon, t, id);
                let playable = list.iter().filter(|s| s.unplayable_reason.is_empty()).count();
                let mut line = if playable > 0 {
                    format!("قُرئت · {playable} مصدرًا قابلًا للتشغيل")
                } else if let Some(e) = &err {
                    format!(
                        "تعذّرت القراءة · {}",
                        e.chars().take(60).collect::<String>()
                    )
                } else if un > 0 {
                    format!("قُرئت · {un} غير قابل للتشغيل مباشرة فقط")
                } else {
                    "قُرئت · لا مصادر لهذا العمل".to_string()
                };
                if !compatible {
                    line.push_str(" · سُئلت رغم عدم إعلان مانيفستها دعم هذا النوع/المعرف");
                }
                let _ = label;
                let _ = tx.send((i, Some(addon), list, un, line));
            });
        }
        drop(tx);
        let mut done = 0usize;
        while let Ok((i, addon, list, un, line)) = rx.recv() {
            done += 1;
            unplayable += un;
            if let Some(a) = addon {
                if a.has_stream() {
                    stream_asked += 1;
                }
                ok_addons.push(a);
            }
            status[i + 1].1 = line;
            sources.extend(list);
            // Publish this group immediately, sorted so far.
            let mut snapshot = sources.clone();
            snapshot.sort_by(|a, b| b.score.cmp(&a.score));
            snapshot.dedup_by(|a, b| a.url == b.url && !a.url.is_empty());
            snapshot.truncate(160);
            {
                let mut s = lock(st);
                s.sources = snapshot;
                s.addons = ok_addons.clone();
                s.sources_note = format!("تُقرأ الإضافات… اكتملت {done} من {total} إضافة");
            }
            publish_source_status(weak, &status);
            render_sources(st, weak);
        }
    });
    sources.sort_by(|a, b| b.score.cmp(&a.score));
    sources.dedup_by(|a, b| a.url == b.url && !a.url.is_empty());
    sources.truncate(160);
    let playable_total = sources.iter().filter(|s| s.unplayable_reason.is_empty()).count();
    {
        let mut s = lock(st);
        s.log(format!(
            "sources: {playable_total} playable, {unplayable} unplayable, {stream_asked} stream addons asked, {} addons accounted",
            status.len().saturating_sub(1)
        ));
        s.sources = sources;
        s.addons = ok_addons;
        s.failed_addons = pull
            .announced
            .iter()
            .map(|(l, r)| format!("{l} — {r}"))
            .collect();
        s.addons_note = pull.note.clone();
        s.sources_note = if playable_total == 0 {
            if unplayable > 0 {
                format!("لا مصادر قابلة للتشغيل مباشرة — وُجد {unplayable} مصدر غير قابل للتشغيل داخل Falcon معلنة أسبابها أدناه، ويُضغط «إعادة القراءة» للمحاولة")
            } else if total == 0 {
                "لا إضافة مصادر متصلة — يُسجَّل الدخول إلى Nuvio لتُسحب الإضافات من السيرفر".to_string()
            } else {
                "لا مصادر لهذا العمل من الإضافات الحالية — حالة كل إضافة معلنة أدناه ويُضغط «إعادة القراءة»".to_string()
            }
        } else {
            format!(
                "{playable_total} مصدرًا قابلًا للتشغيل من {stream_asked} إضافة بث سُئلت كلها — مرتبة بالجودة والديبريد والترجمة العربية، ويُنقر اسم إضافة لتصفية مصادرها وحدها"
            )
        };
    }
    publish_source_status(weak, &status);
    render_addons(st, weak);
    render_sources(st, weak);
}

fn publish_source_status(weak: &Weak<AppWindow>, status: &[(String, String)]) {
    let status = status.to_vec();
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            let model = SOURCE_ADDONS_MODEL.with(|m| {
                let mut slot = m.borrow_mut();
                if slot.is_none() {
                    let model: Rc<VecModel<SourceRow>> = Rc::new(VecModel::default());
                    ui.set_source_addons(ModelRc::from(model.clone()));
                    *slot = Some(model);
                }
                slot.clone().unwrap()
            });
            let rows: Vec<(String, String, bool)> = status
                .iter()
                .map(|(l, d)| (l.clone(), d.clone(), false))
                .collect();
            sync_source_rows(&model, &rows);
        }
    });
}

/// Open the dedicated sources page (page 14) for the current work
/// and only then pull sources from the server + every stream
/// addon. Pressing play on the title page lands here, as Mawj.
fn open_sources_page(st: &Shared, weak: &Weak<AppWindow>) {
    open_sources_page_forced(st, weak, false);
}

fn open_sources_page_forced(st: &Shared, weak: &Weak<AppWindow>, force_page: bool) {
    let (typ, video_id) = {
        let mut s = lock(st);
        s.back_stack.push(8);
        s.sources.clear();
        s.visible_sources.clear();
        s.source_filter = 0;
        s.source_addon_filter.clear();
        (
            s.current.as_ref().map(|t| t.typ.clone()).unwrap_or_default(),
            s.current_video.clone(),
        )
    };
    if typ.is_empty() || video_id.is_empty() {
        toast(weak, "لا عمل مفتوح بعد");
        return;
    }
    let page_enabled = lock(st).sources_page_enabled;
    let auto_source = lock(st).player.auto_source.clone();
    if !force_page {
        // Reuse the last working link for this work (Mawj §12.5).
        if let Some((url, headers, meta)) = saved_last_link(st, &typ, &video_id) {
            let (name, legacy) = {
                let s = lock(st);
                (s.current.as_ref().map(|t| t.name.clone()).unwrap_or_default(), s.legacy_vo)
            };
            lock(st).log("player last-link reused".to_string());
            sync_player_settings(st);
            bridge::play(&url, &name, &headers, "", 0.0, legacy, &meta, "");
            return;
        }
    }
    if !force_page && (!page_enabled || auto_source != "manual") {
        // «صفحة المصادر» off: pull, play the first good source
        // directly, and open the page only when nothing playable.
        set_status(weak, "تُسحب المصادر من السيرفر والإضافات…", true);
        let pool = lock(st).pools.net.clone();
        let st2 = st.clone();
        let weak2 = weak.clone();
        pool.submit(move || {
            fetch_sources(&st2, &weak2, &typ, &video_id);
            let first = auto_pick_source(&st2);
            match first {
                Some(idx) => play_source(&st2, &weak2, idx),
                None => open_sources_page_forced(&st2, &weak2, true),
            }
        });
        return;
    }
    lock(st).log("sources page opened".to_string());
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            ui.set_sources(ModelRc::from(Rc::new(VecModel::<SourceRow>::default())));
            ui.set_source_addons(ModelRc::from(Rc::new(VecModel::<SourceRow>::default())));
            ui.set_source_filter(0);
            ui.set_sources_note("تُسحب المصادر من سيرفر Nuvio ومن كل إضافة بث…".into());
            ui.set_page(14);
            ui.set_busy(true);
            crate::log_stage(&format!("sources page set, page={}", ui.get_page()));
        }
    });
    set_status(weak, "تُسحب المصادر من السيرفر والإضافات…", true);
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak3 = weak.clone();
    pool.submit(move || fetch_sources(&st2, &weak3, &typ, &video_id));
}

fn push_local_progress(st: &Shared, sess: &nuvio::Session) {
    let path = crate::store::data_dir().join("progress.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let (id, typ, video) = (v["id"].as_str().unwrap_or(""), v["typ"].as_str().unwrap_or(""), v["video"].as_str().unwrap_or(""));
    let pos = v["pos"].as_f64().unwrap_or(0.0);
    let dur = v["dur"].as_f64().unwrap_or(0.0);
    if id.is_empty() || pos < 5.0 { return; }
    {
        let mut s = lock(st);
        s.progress.insert(format!("{typ}:{video}"), (pos, dur));
    }
    match nuvio::progress_push(sess, sess.profile_id.max(1), id, typ, video, (pos * 1000.0) as i64, (dur * 1000.0) as i64) {
        Ok(()) => { let _ = std::fs::remove_file(&path); lock(st).log("progress pushed"); }
        Err(e) => lock(st).log(format!("progress push failed: {e}")),
    }
}

fn play_source(st: &Shared, weak: &Weak<AppWindow>, idx: usize) {
    {
        let (direct, name, legacy) = {
            let s = lock(st);
            (s.current.as_ref().map(|t| t.direct_url.clone()).unwrap_or_default(),
             s.current.as_ref().map(|t| t.name.clone()).unwrap_or_default(), s.legacy_vo)
        };
        if !direct.is_empty() {
            bridge::play(&direct, &name, "", "", 0.0, legacy, "", "");
            return;
        }
    }
    let (source, title_name, typ, video_id, legacy, content_id, resume_secs, alt_sources) = {
        let s = lock(st);
        let Some(src) = s.sources.get(idx).cloned() else {
            toast(weak, "لا مصدر متاح بعد — تُنتظر نتائج الإضافات");
            return;
        };
        if !src.unplayable_reason.is_empty() {
            toast(weak, &src.unplayable_reason.clone());
            return;
        }
        (
            src,
            s.current.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
            s.current.as_ref().map(|t| t.typ.clone()).unwrap_or_default(),
            s.current_video.clone(),
            s.legacy_vo,
            s.current.as_ref().map(|t| t.id.clone()).unwrap_or_default(),
            s.progress.get(&format!("{}:{}", s.current.as_ref().map(|t| t.typ.clone()).unwrap_or_default(), s.current_video)).map(|(p, d)| if *d > 0.0 && p / d < 0.95 { *p } else { 0.0 }).unwrap_or(0.0),
            // Alternate playable sources travel with the launch so the
            // player can switch / refresh a dead credentialed link
            // without leaving playback (Mawj reference §9).
            {
                let mut alts: Vec<&crate::data::Source> = s.sources.iter()
                    .filter(|x| x.unplayable_reason.is_empty() && !x.url.is_empty()).collect();
                if s.player.binge_pref && !s.sources.get(idx).map(|x| x.binge_group.is_empty()).unwrap_or(true) {
                    let binge = s.sources[idx].binge_group.clone();
                    alts.sort_by_key(|x| if x.binge_group == binge { 0 } else { 1 });
                }
                alts.into_iter().take(40).map(|x| serde_json::json!({
                "label": if x.label.is_empty() { x.addon.clone() } else { x.label.clone() },
                "url": x.url,
                "headers": x.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"),
                "addon": x.addon,
                "binge": x.binge_group,
            })).collect::<Vec<_>>()
            },
        )
    };
    // Mirror playback start to the trackers once per video (source
    // switches do not re-send); playing again re-arms completion.
    {
        let (title, pct) = {
            let mut s = lock(st);
            let key = format!("{typ}:{video_id}");
            if s.tracker_last_play == key {
                (None, 0.0)
            } else {
                s.tracker_last_play = key.clone();
                if s.tracker_last_completion == key {
                    s.tracker_last_completion.clear();
                }
                let pct = s
                    .progress
                    .get(&key)
                    .map(|(p, d)| if *d > 0.0 { p / d * 100.0 } else { 0.0 })
                    .unwrap_or(0.0);
                (s.current.clone(), pct)
            }
        };
        if let Some(t) = title {
            if !t.id.is_empty() {
                tracker_write(
                    st,
                    t,
                    trackers::TrackerWrite::Watching,
                    trackers::parse_episode(&video_id),
                    pct,
                );
            }
        }
    }
    set_status(weak, "تُجلب الترجمة العربية…", true);
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let addons = lock(&st2).addons.clone();
        // Subtitles must never hold the player hostage: at most
        // 6 subtitle addons, 5s each, all in parallel. The old
        // unbounded fan-out at 25s per addon delayed bridge::play
        // by a minute or more — «اخترت مصدر وما اشتغل».
        let serving: Vec<addons::Addon> = addons
            .into_iter()
            .filter(|a| a.serves("subtitles", &typ, &video_id))
            .take(6)
            .collect();
        let results = parallel_map(serving, 6, |a| addons::subtitles(&a, &typ, &video_id));
        let mut subs: Vec<(String, String)> = results.into_iter().flatten().collect();
        subs.sort_by_key(|(lang, _)| if addons::is_arabic_lang(lang) { 0 } else { 1 });
        let mut seen = HashSet::new();
        subs.retain(|(_, u)| seen.insert(u.clone()));
        subs.truncate(12);
        let arabic = subs.iter().filter(|(l, _)| addons::is_arabic_lang(l)).count();
        {
            let mut s = lock(&st2);
            s.log(format!("subtitles: {} total, {} arabic", subs.len(), arabic));
        }
        let headers = source
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        let subs_text = subs
            .iter()
            .map(|(_, u)| u.clone())
            .collect::<Vec<_>>()
            .join("\n");
        let meta = format!("{content_id}\t{typ}\t{video_id}\t{}", source.binge_group);
        lock(&st2).log(format!(
            "play source: addon {} headers {} response-headers {} subs {} resume {:.0}s",
            source.addon,
            source.headers.len(),
            source.response_headers.len(),
            subs.len(),
            resume_secs
        ));
        let sources_json = serde_json::Value::Array(alt_sources).to_string();
        sync_player_settings(&st2);
        bridge::play(&source.url, &title_name, &headers, &subs_text, resume_secs, legacy, &meta, &sources_json);
        set_status(&weak2, "", false);
    });
}

fn load_live(st: &Shared, weak: &Weak<AppWindow>) {
    if !lock(st).channels.is_empty() {
        return;
    }
    set_status(weak, "تُجلب القنوات…", true);
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let mut channels = Vec::new();
        let playlist = lock(&st2).keys.get("playlist_url").cloned().unwrap_or_default();
        if playlist.starts_with("http") || playlist.starts_with("xtream://") || playlist.starts_with("stalker://") {
            match iptv::playlist_url(&playlist) {
                Ok(list) => channels.extend(list),
                Err(e) => lock(&st2).log(format!("playlist failed: {e}")),
            }
        }
        for code in ["sa", "ae", "eg", "kw", "qa"] {
            if let Ok(list) = iptv::iptv_org_country(code) {
                channels.extend(list);
            }
            if channels.len() >= 240 {
                break;
            }
        }
        channels.truncate(600);
        {
            let mut s = lock(&st2);
            s.log(format!("live channels: {}", channels.len()));
            s.visible_channels = (0..channels.len()).collect();
            s.channels = channels.clone();
        }
        let weak3 = weak2.clone();
        let st3 = st2.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak3.upgrade() else { return };
            let model: Rc<VecModel<UiChannel>> = Rc::new(VecModel::default());
            for ch in &channels {
                model.push(UiChannel {
                    name: ch.name.clone().into(),
                    now: if ch.now.is_empty() { ch.group.clone() } else { format!("الآن: {}", ch.now) }.into(),
                    logo: Image::default(),
                });
            }
            ui.set_channels(ModelRc::from(model.clone()));
            CHANNELS_MODEL.with(|m| *m.borrow_mut() = Some(model));
            for (i, ch) in channels.iter().enumerate() {
                if ch.logo.is_empty() {
                    continue;
                }
                load_image(&st3, ch.logo.clone(), 240, 120, move |img| {
                    CHANNELS_MODEL.with(|m| {
                        if let Some(model) = m.borrow().as_ref() {
                            if let Some(mut c) = model.row_data(i) {
                                c.logo = img;
                                model.set_row_data(i, c);
                            }
                        }
                    });
                });
            }
        });
        set_status(&weak2, "", false);
        render_matches(&st2, &weak2);
    });
}

fn render_channels(st: &Shared, weak: &Weak<AppWindow>, query: &str) {
    let q = query.trim().to_lowercase();
    let channels = lock(st).channels.clone();
    let visible: Vec<usize> = channels.iter().enumerate()
        .filter(|(_, ch)| q.is_empty() || ch.name.to_lowercase().contains(&q) || ch.group.to_lowercase().contains(&q))
        .map(|(i, _)| i).collect();
    lock(st).visible_channels = visible.clone();
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<UiChannel>> = Rc::new(VecModel::default());
        for &i in &visible {
            let ch = &channels[i];
            model.push(UiChannel { name: ch.name.clone().into(), now: if ch.now.is_empty() { ch.group.clone() } else { format!("الآن: {}", ch.now) }.into(), logo: Image::default() });
        }
        ui.set_channels(ModelRc::from(model.clone()));
        CHANNELS_MODEL.with(|m| *m.borrow_mut() = Some(model));
        for (row, &i) in visible.iter().enumerate() {
            let logo = channels[i].logo.clone();
            if logo.is_empty() { continue; }
            load_image(&st2, logo, 240, 120, move |img| {
                CHANNELS_MODEL.with(|m| {
                    if let Some(model) = m.borrow().as_ref() {
                        if let Some(mut c) = model.row_data(row) { c.logo = img; model.set_row_data(row, c); }
                    }
                });
            });
        }
    });
}

fn set_sports_note(weak: &Weak<AppWindow>, msg: &str) {
    let msg = msg.to_string();
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_sports_note(msg.into());
        }
    });
}

/// Render match cards, linking each to a user channel where honest
/// (listed broadcaster/team = shown on; league carrier = candidate).
fn render_matches(st: &Shared, weak: &Weak<AppWindow>) {
    let now = sports::now_epoch();
    let rows: Vec<MatchRow> = {
        let mut s = lock(st);
        let channels = s.channels.clone();
        let mut links = Vec::new();
        let mut rows = Vec::new();
        for m in &s.matches {
            let link = sports::match_channel(m, &channels);
            links.push(link.map(|(i, _)| i));
            let meta = match m.state.as_str() {
                "in" => format!("مباشر {} · {} - {}", m.clock, m.home_score, m.away_score),
                "post" => format!("انتهت · {} - {}", m.home_score, m.away_score),
                _ => "لم تبدأ بعد".to_string(),
            };
            let channel = match link {
                Some((i, true)) => format!("تُعرض على: {} — يُنقر للتشغيل", channels[i].name),
                Some((i, false)) => {
                    format!("قناة مرشّحة: {} — يُنقر للتشغيل والتحقق", channels[i].name)
                }
                None => "لا قناة مطابقة في القائمة بعد".to_string(),
            };
            rows.push(MatchRow {
                title: format!(
                    "{} × {}",
                    sports::arabic_team(&m.home),
                    sports::arabic_team(&m.away)
                )
                .into(),
                detail: format!("{} · {}", m.league, sports::riyadh_label(m.kickoff, now)).into(),
                meta: meta.into(),
                channel: channel.into(),
                live: m.state == "in",
                has_channel: link.is_some(),
            });
        }
        s.match_channels = links;
        rows
    };
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak2.upgrade() {
            let model: Rc<VecModel<MatchRow>> = Rc::new(VecModel::default());
            for r in rows {
                model.push(r);
            }
            ui.set_matches(ModelRc::from(model));
        }
    });
}

/// Honest sports line: counts, source, last successful update in
/// Riyadh time, and the auto-refresh promise while live is open.
fn sports_note_text(st: &Shared) -> String {
    let s = lock(st);
    let n = s.matches.len();
    let live = s.matches.iter().filter(|m| m.state == "in").count();
    let updated = if s.sports_fetched_at > 0 {
        format!(
            " — آخر تحديث {} بتوقيت الرياض",
            sports::riyadh_clock(s.sports_fetched_at)
        )
    } else {
        String::new()
    };
    let auto = if sports::has_live_or_soon(&s.matches, sports::now_epoch()) {
        " · تُحدَّث النتائج تلقائيًا كل دقيقة أثناء فتح مباشر"
    } else {
        ""
    };
    let err = if s.sports_auto_error {
        " · تعذّر آخر تحديث تلقائي وتُعرض آخر نتائج ناجحة"
    } else {
        ""
    };
    if n == 0 {
        format!("لا مباريات اليوم أو في الأيام القادمة في الدوريات المتابَعة{updated}{err}")
    } else {
        format!("{n} مباراة ({live} مباشرة الآن) — المصدر ESPN بلا مفتاح{updated}{auto}{err}")
    }
}

fn finish_sports(st: &Shared, weak: &Weak<AppWindow>, result: Result<Vec<sports::Match>, String>, auto: bool) {
    match result {
        Ok(matches) => {
            let n = matches.len();
            let live = matches.iter().filter(|m| m.state == "in").count();
            {
                let mut s = lock(st);
                s.log(format!(
                    "sports {}: {n} ({live} live)",
                    if auto { "auto-refresh" } else { "matches" }
                ));
                s.matches = matches;
                s.sports_fetched_at = sports::now_epoch();
                s.sports_fetching = false;
                s.sports_auto_error = false;
            }
            render_matches(st, weak);
            set_sports_note(weak, &sports_note_text(st));
        }
        Err(e) => {
            {
                let mut s = lock(st);
                s.log(format!("sports failed: {e}"));
                s.sports_fetching = false;
                if auto {
                    s.sports_auto_error = true;
                }
            }
            if auto && lock(st).sports_fetched_at > 0 {
                // Keep the last good scores; the note says so.
                set_sports_note(weak, &sports_note_text(st));
            } else {
                set_sports_note(
                    weak,
                    "تعذّر جلب المباريات — يُعاد الطلب بزر «تحديث المباريات»",
                );
            }
        }
    }
}

fn load_sports(st: &Shared, weak: &Weak<AppWindow>, force: bool) {
    {
        let mut s = lock(st);
        if s.sports_fetching {
            return;
        }
        if !force && sports::now_epoch() - s.sports_fetched_at < 300 && s.sports_fetched_at > 0 {
            drop(s);
            render_matches(st, weak);
            set_sports_note(weak, &sports_note_text(st));
            return;
        }
        s.sports_fetching = true;
        s.sports_attempt_at = sports::now_epoch();
    }
    set_sports_note(weak, "تُجلب المباريات…");
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let result = sports::fetch_matches();
        finish_sports(&st2, &weak2, result, false);
    });
}

/// Periodic refresh while the live page is open (driven by the UI
/// timer, which stops calling it off that page): re-fetches only
/// leagues with a live/imminent fixture, at most once a minute.
fn load_sports_auto(st: &Shared, weak: &Weak<AppWindow>) {
    let current = {
        let mut s = lock(st);
        let now = sports::now_epoch();
        if s.sports_fetching
            || s.sports_fetched_at == 0
            || now - s.sports_attempt_at < 55
            || !sports::has_live_or_soon(&s.matches, now)
        {
            return;
        }
        s.sports_fetching = true;
        s.sports_attempt_at = now;
        s.matches.clone()
    };
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let result = sports::refresh_live(&current);
        finish_sports(&st2, &weak2, result, true);
    });
}

/// Play a channel by its index in the full channel list.
fn play_channel_at(st: &Shared, weak: &Weak<AppWindow>, idx: usize) {
    let (ch, legacy) = {
        let s = lock(st);
        (s.channels.get(idx).cloned(), s.legacy_vo)
    };
    if let Some(ch) = ch {
        if ch.url.starts_with("stalker-cmd:") {
            let pool = lock(st).pools.net.clone();
            let weak2 = weak.clone();
            pool.submit(move || match iptv::stalker_resolve(&ch.url) {
                Ok(link) => bridge::play(&link, &ch.name, "", "", 0.0, legacy, "", ""),
                Err(e) => toast(&weak2, &e),
            });
            return;
        }
        let headers = ch
            .headers
            .iter()
            .map(|(k, v)| format!("{k}: {v}"))
            .collect::<Vec<_>>()
            .join("\n");
        bridge::play(&ch.url, &ch.name, &headers, "", 0.0, legacy, "", "");
    } else {
        toast(weak, "القناة غير متاحة");
    }
}

fn render_addons(st: &Shared, weak: &Weak<AppWindow>) {
    let (addons, failed, note) = { let s = lock(st); (s.addons.clone(), s.failed_addons.clone(), s.addons_note.clone()) };
    let weak2 = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<SourceRow>> = Rc::new(VecModel::default());
        for a in &addons {
            let kinds: Vec<&str> = a.resources.iter().map(|(r, _, _)| r.as_str()).collect();
            model.push(SourceRow { label: a.name.clone().into(), detail: format!("{} كتالوجًا — {}", a.catalogs.len(), kinds.join("، ")).into(), dim: false });
        }
        for f in &failed {
            model.push(SourceRow { label: "إضافة متعذّرة".into(), detail: f.clone().into(), dim: true });
        }
        ui.set_addon_rows(ModelRc::from(model));
        ui.set_addons_note(note.into());
    });
}

fn set_yt_note(weak: &Weak<AppWindow>, msg: &str) {
    let msg = msg.to_string();
    let weak = weak.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_yt_note(msg.into());
        }
    });
}

fn render_yt(st: &Shared, weak: &Weak<AppWindow>) {
    let videos = lock(st).yt_videos.clone();
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<YtRow>> = Rc::new(VecModel::default());
        for v in &videos {
            let meta = if v.channel.is_empty() {
                v.meta.clone()
            } else if v.meta.is_empty() {
                v.channel.clone()
            } else {
                format!("{} · {}", v.channel, v.meta)
            };
            model.push(YtRow { title: v.title.clone().into(), meta: meta.into(), thumb: Image::default() });
        }
        ui.set_yt_rows(ModelRc::from(model.clone()));
        YT_MODEL.with(|m| *m.borrow_mut() = Some(model));
        for (i, v) in videos.iter().enumerate() {
            if v.thumb.is_empty() { continue; }
            load_image(&st2, v.thumb.clone(), 480, 270, move |img| {
                YT_MODEL.with(|m| {
                    if let Some(model) = m.borrow().as_ref() {
                        if let Some(mut r) = model.row_data(i) {
                            r.thumb = img;
                            model.set_row_data(i, r);
                        }
                    }
                });
            });
        }
    });
}

/// Search (Some query) or trending (None) on the net pool. No key is
/// ever required; the optional Data key only upgrades trending.
fn load_yt(st: &Shared, weak: &Weak<AppWindow>, query: Option<String>) {
    if !lock(st).yt_enabled {
        set_yt_note(weak, "ميزة يوتيوب موقوفة — تُشغَّل من مفتاح الميزة أعلاه");
        return;
    }
    set_yt_note(weak, if query.is_some() { "يُبحث في يوتيوب…" } else { "يُجلب الرائج…" });
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || {
        let data_key = lock(&st2).keys.get("youtube").cloned().unwrap_or_default();
        let result = match &query {
            Some(q) => youtube::search(q).map(|v| (v, String::new())),
            None => youtube::trending(&data_key).map(|(v, official)| {
                (v, if official {
                    "الرائج الرسمي الأكثر رواجًا في السعودية (مفتاح Data الاختياري)".to_string()
                } else {
                    "يُعرض بترتيب المشاهدات من Innertube بلا مفتاح؛ وبمفتاح Data الاختياري يُعرض الرائج الرسمي".to_string()
                })
            }),
        };
        match result {
            Ok((videos, note)) => {
                let n = videos.len();
                {
                    let mut s = lock(&st2);
                    s.log(format!("youtube results: {n}"));
                    s.yt_videos = videos;
                }
                render_yt(&st2, &weak2);
                set_yt_note(&weak2, &if n == 0 {
                    "لا نتائج — تُجرَّب كلمة أخرى".to_string()
                } else if note.is_empty() {
                    format!("{n} نتيجة — يُنقر مقطع للتشغيل الداخلي بلا إعلانات")
                } else {
                    format!("{n} مقطعًا · {note}")
                });
            }
            Err(e) => {
                lock(&st2).log(format!("youtube failed: {e}"));
                set_yt_note(&weak2, "تعذّر جلب مقاطع يوتيوب — يُتحقق من الاتصال ثم تُعاد المحاولة");
            }
        }
    });
}


/// Render this work's music rows (title page). Only called with a
/// trusted match; an empty model keeps the section hidden.
fn render_music(st: &Shared, weak: &Weak<AppWindow>, tracks: Vec<music::Track>, note: String) {
    lock(st).music = tracks.clone();
    let weak2 = weak.clone();
    let st2 = st.clone();
    let _ = slint::invoke_from_event_loop(move || {
        let Some(ui) = weak2.upgrade() else { return };
        let model: Rc<VecModel<MusicRow>> = Rc::new(VecModel::default());
        for t in &tracks {
            model.push(MusicRow {
                label: t.label.clone().into(),
                detail: t.detail.clone().into(),
                thumb: Image::default(),
            });
        }
        MUSIC_MODEL.with(|m| *m.borrow_mut() = Some(model.clone()));
        ui.set_t_music(ModelRc::from(model));
        ui.set_t_music_note(note.into());
        for (i, t) in tracks.into_iter().enumerate() {
            if t.artwork.is_empty() {
                continue;
            }
            load_image(&st2, t.artwork, 160, 160, move |img| {
                MUSIC_MODEL.with(|m| {
                    if let Some(model) = m.borrow().as_ref() {
                        if let Some(mut row) = model.row_data(i) {
                            row.thumb = img;
                            model.set_row_data(i, row);
                        }
                    }
                });
            });
        }
    });
}

/// Play one work-music row: AnimeThemes files directly in libmpv;
/// soundtrack rows via ad-free YouTube with the video title verified
/// against the track name, else the labelled 30s iTunes preview.
fn play_music(st: &Shared, weak: &Weak<AppWindow>, idx: usize) {
    let (track, legacy, yt_enabled) = {
        let s = lock(st);
        (s.music.get(idx).cloned(), s.legacy_vo, s.yt_enabled)
    };
    let Some(track) = track else {
        toast(weak, "المقطع غير متاح");
        return;
    };
    if let Some(query) = track.url.strip_prefix("ytq:") {
        if !yt_enabled {
            if !track.preview.is_empty() {
                toast(weak, "تُشغَّل معاينة ٣٠ ثانية — ميزة يوتيوب موقوفة");
                bridge::play(&track.preview, &track.label, "", "", 0.0, legacy, "", "");
            } else {
                toast(weak, "ميزة يوتيوب موقوفة — تُشغَّل من إعدادات يوتيوب");
            }
            return;
        }
        toast(weak, "يُبحث عن المقطع ويُشغَّل بلا إعلانات…");
        let query = query.to_string();
        let pool = lock(st).pools.net.clone();
        let st2 = st.clone();
        let weak2 = weak.clone();
        pool.submit(move || {
            let want = music::norm(&track.label);
            let found = youtube::search(&query).ok().and_then(|videos| {
                videos
                    .into_iter()
                    .find(|v| !want.is_empty() && music::norm(&v.title).contains(&want))
            });
            match found {
                Some(video) => match youtube::resolve(&video.id) {
                    Ok(stream) => {
                        lock(&st2).log(format!("work music play: {} via {}", video.id, track.source));
                        let meta = if stream.skips.is_empty() {
                            String::new()
                        } else {
                            format!(
                                "sponsor\t{}",
                                stream
                                    .skips
                                    .iter()
                                    .map(|(a, b)| format!("{a:.2}-{b:.2}"))
                                    .collect::<Vec<_>>()
                                    .join(",")
                            )
                        };
                        bridge::play(&stream.url, &track.label, "", &stream.subs.join("\n"), 0.0, legacy, &meta, "");
                    }
                    Err(e) => {
                        lock(&st2).log(format!("work music resolve failed: {e}"));
                        play_music_preview(&weak2, &track, legacy);
                    }
                },
                None => {
                    lock(&st2).log("work music: no title-verified youtube match");
                    play_music_preview(&weak2, &track, legacy);
                }
            }
        });
    } else {
        lock(st).log(format!("work music play direct: {}", track.source));
        bridge::play(&track.url, &track.label, "", "", 0.0, legacy, "", "");
    }
}

fn play_music_preview(weak: &Weak<AppWindow>, track: &music::Track, legacy: bool) {
    if track.preview.is_empty() {
        toast(weak, "تعذّر العثور على تشغيل موثوق لهذا المقطع");
    } else {
        toast(weak, "تُشغَّل معاينة ٣٠ ثانية من iTunes");
        bridge::play(&track.preview, &track.label, "", "", 0.0, legacy, "", "");
    }
}

/// Resolve HLS (visionOS, iOS fallback) + SponsorBlock, then play in
/// libmpv. Segments ride in the meta extra as "sponsor\tstart-end,…".
fn play_yt(st: &Shared, weak: &Weak<AppWindow>, idx: usize) {
    let (video, legacy, enabled) = {
        let s = lock(st);
        (s.yt_videos.get(idx).cloned(), s.legacy_vo, s.yt_enabled)
    };
    if !enabled {
        toast(weak, "ميزة يوتيوب موقوفة");
        return;
    }
    let Some(video) = video else {
        toast(weak, "المقطع غير متاح");
        return;
    };
    set_yt_note(weak, "يُستخرج بث المقطع بلا إعلانات…");
    let pool = lock(st).pools.net.clone();
    let st2 = st.clone();
    let weak2 = weak.clone();
    pool.submit(move || match youtube::resolve(&video.id) {
        Ok(stream) => {
            {
                let mut s = lock(&st2);
                s.log(format!(
                    "youtube play: {} subs {} skips {}",
                    video.id,
                    stream.subs.len(),
                    stream.skips.len()
                ));
            }
            let title = if stream.title.is_empty() { video.title.clone() } else { stream.title.clone() };
            let meta = if stream.skips.is_empty() {
                String::new()
            } else {
                format!(
                    "sponsor\t{}",
                    stream.skips.iter().map(|(a, b)| format!("{a:.2}-{b:.2}")).collect::<Vec<_>>().join(",")
                )
            };
            bridge::play(&stream.url, &title, "", &stream.subs.join("\n"), 0.0, legacy, &meta, "");
            set_yt_note(&weak2, "");
        }
        Err(e) => {
            lock(&st2).log(format!("youtube resolve failed: {e}"));
            set_yt_note(&weak2, &e);
        }
    });
}


/// Apply the seasonal layer over the chosen identity: tint +
/// ornament only, never layout/fonts/navigation/text colours.
/// Logs only on change so the 300ms tick can re-check the date.
fn apply_season(ui: &AppWindow, st: &Shared) {
    // Owner order: one identity only — seasonal layer removed.
    let _ = st;
    ui.global::<Theme>().set_season(0);
    ui.set_season_note("".into());
    if true { return; }
    #[allow(unreachable_code)]
    let (mode, manual) = {
        let s = lock(st);
        (s.season_mode, s.season_manual)
    };
    let applied = applied_season(mode, manual, sports::now_epoch());
    if ui.global::<Theme>().get_season() != applied {
        ui.global::<Theme>().set_season(applied);
        lock(st).log(format!(
            "season active: {applied} ({}) mode={mode}",
            season_name(applied)
        ));
    }
    ui.set_season_mode(mode);
    ui.set_season_manual(manual);
    ui.set_season_note(
        match mode {
            1 => "الطبقة الموسمية موقوفة — تُعرض الهوية المختارة وحدها".to_string(),
            2 => format!(
                "معاينة يدوية: {} — يُختار «تلقائي» لتتبّع تاريخ اليوم",
                season_name(manual)
            ),
            _ => format!(
                "الموسم المطبق الآن: {} — يُختار تلقائيًا بحسب تاريخ اليوم بتوقيت الرياض",
                season_name(applied)
            ),
        }
        .into(),
    );
}

fn diag_text(st: &Shared) -> String {
    let s = lock(st);
    let mut out = String::new();
    out.push_str(&format!("Falcon {}\n", env!("CARGO_PKG_VERSION")));
    out.push_str(&format!(
        "الحساب: {}\n",
        s.session.as_ref().map(|x| x.email.as_str()).unwrap_or("دون حساب")
    ));
    out.push_str(&format!(
        "الإضافات: {} ناجحة، {} فاشلة\n",
        s.addons.len(),
        s.failed_addons.len()
    ));
    for a in &s.addons {
        out.push_str(&format!("- {}\n", a.name));
    }
    out.push_str("الهوية: انقضاضة الفجر (واحدة)\n");
    out.push_str(&format!(
        "الثيم الموسمي: الوضع {}، المطبق {} ({})، اليدوي {} ({})\n",
        match s.season_mode { 1 => "موقوف", 2 => "يدوي للمعاينة", _ => "تلقائي" },
        season_name(applied_season(s.season_mode, s.season_manual, sports::now_epoch())),
        applied_season(s.season_mode, s.season_manual, sports::now_epoch()),
        season_name(s.season_manual),
        s.season_manual
    ));
    out.push_str(&format!("صفوف الرئيسية: {}\n", s.rows.len()));
    out.push_str(&format!(
        "مكتبتي: {} عملًا، موسوم مشاهَدًا: {}\n",
        s.library.len(),
        s.watched.len()
    ));
    if !s.taste_line.is_empty() {
        out.push_str(&format!("{}\n", s.taste_line));
    }
    if !s.extras_line.is_empty() {
        out.push_str(&format!("{}\n", s.extras_line));
    }
    out.push_str(&format!("القادم: {} عنصرًا\n", s.upcoming.len()));
    out.push_str(&format!(
        "تنبيهات الحلقات: {} — {} مجدولًا، {} عملًا موقوفًا، إذن الإشعارات {}\n",
        if s.alerts_enabled { "مفعّلة" } else { "موقوفة" },
        s.alerts_plan.len(),
        s.alerts_muted.len(),
        if bridge::alerts_permission() { "ممنوح" } else { "غير ممنوح" }
    ));
    out.push_str(&format!(
        "الرياضة: {} مباراة — آخر تحديث {}\n",
        s.matches.len(),
        if s.sports_fetched_at > 0 {
            sports::riyadh_clock(s.sports_fetched_at)
        } else {
            "لم يُجلب بعد".to_string()
        }
    ));
    if let Some(e) = &s.entity {
        out.push_str(&format!(
            "آخر صفحة شخص/شركة: {} ({}) — {} عملًا، {} متعاونًا\n",
            e.name,
            e.kind,
            e.works.len(),
            e.collaborators.len()
        ));
    }
    out.push_str(&format!(
        "المشغّل: {}\n",
        if s.legacy_vo {
            "المسار القديم vo=gpu (مفتاح الرجوع)"
        } else {
            "المسار الآمن vo=mediacodec_embed + hwdec=mediacodec"
        }
    ));
    if !s.simkl_line.is_empty() {
        out.push_str(&format!("{}\n", s.simkl_line));
    }
    if !s.mdblist_line.is_empty() {
        out.push_str(&format!("{}\n", s.mdblist_line));
    }
    out.push_str(&format!(
        "الكتابة الراجعة إلى Simkl/MDBList: {} ناجحة، {} فاشلة{}\n",
        s.tracker_write_ok,
        s.tracker_write_fail,
        if s.tracker_write_last.is_empty() {
            String::new()
        } else {
            format!(" — آخرها: {}", s.tracker_write_last)
        }
    ));
    out.push_str(&format!(
        "خلفية الصقر خلف كل الصفحات: {}\n",
        if s.animated_bg { "فيديو الصقر المتحرك" } else { "«انقضاضة الفجر» ثابتة بكامل ألوانها" }
    ));
    out.push_str(&format!("يوتيوب: {} — {} مقطعًا معروضًا\n", if s.yt_enabled { "مفعّلة" } else { "موقوفة" }, s.yt_videos.len()));
    out.push_str(&format!(
        "موسيقى العمل الحالي: {} مقطعًا{}\n",
        s.music.len(),
        s.music.first().map(|t| format!(" من {}", t.source)).unwrap_or_default()
    ));
    out.push_str("المفاتيح المحفوظة (الطول فقط):\n");
    for (k, v) in &s.keys {
        out.push_str(&format!("- {k}: {} حرفًا\n", v.chars().count()));
    }
    out.push_str("\nسجل المراحل:\n");
    for line in &s.diag {
        out.push_str(line);
        out.push('\n');
    }
    out
}

pub fn wire(ui: &AppWindow, st: &Shared) {
    let weak = ui.as_weak();

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_login(move |email, password| {
            let email = email.trim().to_string();
            let password = password.to_string();
            if email.is_empty() || password.is_empty() {
                set_status(&weak, "يُدخل البريد وكلمة المرور", false);
                return;
            }
            set_status(&weak, "يُسجَّل الدخول…", true);
            let pool = lock(&st).pools.net.clone();
            let st2 = st.clone();
            let weak2 = weak.clone();
            pool.submit(move || match nuvio::login(&email, &password) {
                Ok(sess) => {
                    let saved = {
                        let mut s = lock(&st2);
                        s.session = Some(sess);
                        s.account_note.clear();
                        let ok = s.persist();
                        s.log(format!("nuvio login ok, session_saved={ok}"));
                        ok
                    };
                    if !saved {
                        set_status(&weak2, "سُجّل الدخول لكن تعذّر حفظ الجلسة مشفرة — تُعاد المحاولة", false);
                    } else {
                        set_status(&weak2, "سُجّل الدخول — تُجلب الإضافات ومتابعة المشاهدة والمكتبة من الحساب…", true);
                    }
                    {
                        let line = account_line(&st2);
                        let weak4 = weak2.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak4.upgrade() {
                                ui.set_account_line(line.into());
                            }
                        });
                    }
                    let weak3 = weak2.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak3.upgrade() {
                            ui.set_pass_text(SharedString::default());
                            ui.set_page(1);
                        }
                    });
                    refresh_account(&st2, &weak2);
                }
                Err(e) => set_status(&weak2, &e, false),
            });
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_guest(move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_page(1);
            }
            refresh_account(&st, &weak);
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_nav(move |page| {
            lock(&st).back_stack.clear();
            if let Some(ui) = weak.upgrade() {
                ui.set_page(page);
                ui.set_status(SharedString::default());
            }
            match page {
                3 | 4 | 5 => {
                    let titles: Vec<Title> = {
                        let s = lock(&st);
                        let mut seen = HashSet::new();
                        let mut out = Vec::new();
                        if page == 5 {
                            for t in &s.library {
                                if seen.insert(format!("{}:{}", t.typ, t.id)) {
                                    out.push(t.clone());
                                }
                            }
                        }
                        for row in &s.rows {
                            if page == 5 && row.title != "متابعة المشاهدة" {
                                continue;
                            }
                            for t in &row.titles {
                                let type_ok = match page {
                                    3 => t.typ == "movie",
                                    4 => t.typ == "series" || t.typ == "anime",
                                    _ => true,
                                };
                                if type_ok && seen.insert(format!("{}:{}", t.typ, t.id)) {
                                    out.push(t.clone());
                                }
                            }
                        }
                        out
                    };
                    if titles.is_empty() {
                        set_status(
                            &weak,
                            "لا محتوى بعد — يُسجَّل الدخول أو يُحدَّث الكتالوج",
                            false,
                        );
                    }
                    render_grid(&st, &weak, titles);
                    if page == 5 {
                        render_taste(&st, &weak);
                        enrich_taste(&st, &weak);
                    }
                }
                6 => {
                    load_live(&st, &weak);
                    load_sports(&st, &weak, false);
                }
                7 => render_addons(&st, &weak),
                13 => {
                    let (enabled, empty) = {
                        let s = lock(&st);
                        (s.yt_enabled, s.yt_videos.is_empty())
                    };
                    if let Some(ui) = weak.upgrade() {
                        ui.set_yt_enabled(enabled);
                    }
                    if enabled && empty {
                        load_yt(&st, &weak, None);
                    }
                }
                9 => {
                    let text = diag_text(&st);
                    let exit = lock(&st).exit_text.clone();
                    if let Some(ui) = weak.upgrade() {
                        ui.set_diag_text(text.into());
                        ui.set_exit_text(exit.into());
                    }
                }
                10 => {
                    let s = lock(&st);
                    if let Some(ui) = weak.upgrade() {
                        ui.set_tmdb_key(
                            s.keys.get("tmdb").cloned().unwrap_or_default().into(),
                        );
                        ui.set_gemini_key(
                            s.keys.get("gemini").cloned().unwrap_or_default().into(),
                        );
                        ui.set_simkl_key(
                            s.keys.get("simkl").cloned().unwrap_or_default().into(),
                        );
                        ui.set_mdblist_key(
                            s.keys.get("mdblist").cloned().unwrap_or_default().into(),
                        );
                        ui.set_youtube_key(
                            s.keys.get("youtube").cloned().unwrap_or_default().into(),
                        );
                        ui.set_simkl_state(s.simkl_line.clone().into());
                        ui.set_mdblist_state(s.mdblist_line.clone().into());
                        ui.set_keys_state(
                            if s.keys.is_empty() {
                                "لا مفاتيح محفوظة بعد".to_string()
                            } else {
                                format!("{} مفاتيح محفوظة مشفّرة", s.keys.len())
                            }
                            .into(),
                        );
                    }
                }
                _ => {}
            }
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_open_card(move |id, typ| {
            if let Some(ui) = weak.upgrade() {
                lock(&st).back_stack.push(ui.get_page());
            }
            open_title(&st, &weak, id.to_string(), typ.to_string());
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_search(move |query| {
            let query = query.trim().to_string();
            if query.is_empty() {
                return;
            }
            {
                let mut s = lock(&st);
                let mut hist: Vec<String> = s.keys.get("search_history").cloned().unwrap_or_default()
                    .split('\n').filter(|x| !x.is_empty() && *x != query).map(|x| x.to_string()).collect();
                hist.insert(0, query.clone());
                hist.truncate(8);
                s.keys.insert("search_history".to_string(), hist.join("\n"));
                s.persist();
                let line = hist.join(" · ");
                if let Some(ui) = weak.upgrade() {
                    ui.set_search_history(line.into());
                }
            }
            set_status(&weak, "يُبحث في كتالوجات الإضافات…", true);
            let pool = lock(&st).pools.net.clone();
            let st2 = st.clone();
            let weak2 = weak.clone();
            pool.submit(move || {
                let addons = lock(&st2).addons.clone();
                let results = parallel_map(addons, 6, |a| addons::search_in(&a, &query));
                let mut seen = HashSet::new();
                let mut titles: Vec<Title> = Vec::new();
                for t in results.into_iter().flatten() {
                    if seen.insert(format!("{}:{}", t.typ, t.id)) {
                        titles.push(t);
                    }
                }
                {
                    let mut s = lock(&st2);
                    for t in &titles {
                        s.titles
                            .entry(format!("{}:{}", t.typ, t.id))
                            .or_insert_with(|| t.clone());
                    }
                    s.log(format!("search results: {}", titles.len()));
                }
                if titles.is_empty() {
                    set_status(&weak2, "لا نتائج — تُجرَّب كلمة أخرى", false);
                } else {
                    set_status(&weak2, &format!("{} نتيجة", titles.len()), false);
                }
                render_grid(&st2, &weak2, titles);
            });
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_play_best(move || open_sources_page(&st, &weak));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_play_source(move |idx| {
            let real = lock(&st)
                .visible_sources
                .get(idx.max(0) as usize)
                .copied()
                .unwrap_or(idx.max(0) as usize);
            play_source(&st, &weak, real);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_retry_sources(move || {
            let (typ, video_id) = {
                let s = lock(&st);
                (
                    s.current.as_ref().map(|t| t.typ.clone()).unwrap_or_default(),
                    s.current_video.clone(),
                )
            };
            if typ.is_empty() || video_id.is_empty() {
                return;
            }
            set_status(&weak, "تُعاد قراءة المصادر من كل إضافة…", true);
            let pool = lock(&st).pools.net.clone();
            let st2 = st.clone();
            let weak2 = weak.clone();
            pool.submit(move || fetch_sources(&st2, &weak2, &typ, &video_id));
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_source_filter(move |f| {
            lock(&st).source_filter = f;
            let weak2 = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak2.upgrade() {
                    ui.set_source_filter(f);
                }
            });
            render_sources(&st, &weak);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_source_addon(move |name| {
            {
                let mut s = lock(&st);
                if s.source_addon_filter == name.as_str() {
                    s.source_addon_filter.clear();
                } else {
                    s.source_addon_filter = name.to_string();
                }
            }
            render_sources(&st, &weak);
        });
    }
    {
        let st = st.clone();
        ui.on_set_sources_page_enabled(move |on| {
            let mut s = lock(&st);
            s.sources_page_enabled = on;
            s.persist();
            s.log(format!("sources_page_enabled={on}"));
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_toggle_library(move || {
            let (title, sess, present) = {
                let s = lock(&st);
                let Some(t) = s.current.clone() else { return };
                let present = s.library.iter().any(|x| x.id == t.id && x.typ == t.typ);
                (t, s.session.clone(), present)
            };
            {
                let mut s = lock(&st);
                if present {
                    s.library.retain(|x| !(x.id == title.id && x.typ == title.typ));
                } else {
                    s.library.insert(0, title.clone());
                }
                s.log(if present { "library remove" } else { "library add" });
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_t_in_library(!present);
            }
            render_taste(&st, &weak);
            tracker_write(
                &st,
                title.clone(),
                if present {
                    trackers::TrackerWrite::Remove
                } else {
                    trackers::TrackerWrite::Plan
                },
                None,
                0.0,
            );
            if let Some(sess) = sess {
                let pool = lock(&st).pools.net.clone();
                let st2 = st.clone();
                pool.submit(move || {
                    let r = if present {
                        nuvio::library_delete(&sess, &title.id, &title.typ)
                    } else {
                        nuvio::library_push(&sess, &title.id, &title.typ, &title.name, &title.poster, &title.background)
                    };
                    if let Err(e) = r {
                        lock(&st2).log(format!("library sync failed: {e}"));
                    }
                });
            }
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_ask_assistant(move |q| {
            let q = q.trim().to_string();
            if q.is_empty() { return; }
            let (key, title, overview) = {
                let s = lock(&st);
                (s.keys.get("gemini").cloned().unwrap_or_default(),
                 s.current.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
                 s.current.as_ref().map(|t| t.overview.clone()).unwrap_or_default())
            };
            if key.is_empty() {
                toast(&weak, "يُدخل مفتاح Gemini من الإعدادات أولًا");
                return;
            }
            set_status(&weak, "يُسأل المساعد…", true);
            let pool = lock(&st).pools.net.clone();
            let weak2 = weak.clone();
            pool.submit(move || {
                let answer = assistant::ask(&key, &title, &overview, &q)
                    .unwrap_or_else(|e| format!("تعذّر الرد: {e}"));
                let weak3 = weak2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = weak3.upgrade() {
                        ui.set_assistant_a(answer.into());
                        ui.set_busy(false);
                        ui.set_status(SharedString::default());
                    }
                });
            });
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_download_best(move || {
            let (src, name, direct) = {
                let s = lock(&st);
                (s.sources.first().cloned(),
                 s.current.as_ref().map(|t| t.name.clone()).unwrap_or_default(),
                 s.current.as_ref().map(|t| t.direct_url.clone()).unwrap_or_default())
            };
            if !direct.is_empty() {
                bridge::download(&direct, &name, "");
            } else if let Some(src) = src {
                if src.url.starts_with("http") {
                    let headers = src.headers.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n");
                    bridge::download(&src.url, &name, &headers);
                } else {
                    toast(&weak, "المصدر غير قابل للتنزيل المباشر");
                }
            } else {
                open_sources_page(&st, &weak);
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_add_server(move |spec| {
            let spec = spec.trim().to_string();
            if !spec.starts_with("jellyfin://") {
                toast(&weak, "الصيغة: jellyfin://الخادم|المستخدم|كلمة المرور");
                return;
            }
            {
                let mut s = lock(&st);
                s.keys.insert("jellyfin".to_string(), spec);
                s.persist();
                s.log("jellyfin server saved");
            }
            refresh_account(&st, &weak);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_add_addon(move |url| {
            let mut url = url.trim().to_string();
            if url.starts_with("stremio://") { url = format!("https://{}", &url[10..]); }
            if !url.starts_with("http") {
                toast(&weak, "يُلصق رابط إضافة يبدأ بـ http");
                return;
            }
            url = nuvio::ensure_manifest_suffix(&url);
            {
                let mut s = lock(&st);
                let existing = s.keys.get("manual_addons").cloned().unwrap_or_default();
                if !existing.lines().any(|l| l.trim() == url) {
                    s.keys.insert("manual_addons".to_string(), format!("{existing}\n{url}"));
                    s.persist();
                }
                s.log("manual addon saved");
            }
            refresh_account(&st, &weak);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_mark_watched(move || {
            let (title, sess) = {
                let mut s = lock(&st);
                let Some(t) = s.current.clone() else { return };
                s.watched.insert(format!("{}:{}", t.typ, t.id));
                s.log("marked watched");
                (t, s.session.clone())
            };
            if let Some(ui) = weak.upgrade() { ui.set_t_watched(true); }
            render_taste(&st, &weak);
            tracker_write(
                &st,
                title.clone(),
                trackers::TrackerWrite::WatchedTitle,
                None,
                100.0,
            );
            if let Some(sess) = sess {
                let pool = lock(&st).pools.net.clone();
                let st2 = st.clone();
                pool.submit(move || {
                    if let Err(e) = nuvio::watched_push(&sess, sess.profile_id.max(1), &title.id, &title.typ) {
                        lock(&st2).log(format!("watched sync failed: {e}"));
                    }
                });
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_add_playlist(move |url| {
            let url = url.trim().to_string();
            if !url.starts_with("http") && !url.starts_with("xtream://") && !url.starts_with("stalker://") {
                set_status(&weak, "يُلصق رابط قائمة يبدأ بـ http", false);
                return;
            }
            {
                let mut s = lock(&st);
                s.keys.insert("playlist_url".to_string(), url);
                s.channels.clear();
                s.persist();
                s.log("playlist saved");
            }
            load_live(&st, &weak);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_open_episode(move |video_id| {
            let (typ, video_id) = {
                let mut s = lock(&st);
                s.current_video = video_id.to_string();
                (
                    s.current.as_ref().map(|t| t.typ.clone()).unwrap_or_default(),
                    video_id.to_string(),
                )
            };
            let _ = (typ, video_id);
            open_sources_page(&st, &weak);
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_search_channels(move |q| render_channels(&st, &weak, &q));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_play_channel(move |idx| {
            let real = lock(&st)
                .visible_channels
                .get(idx.max(0) as usize)
                .copied()
                .unwrap_or(idx.max(0) as usize);
            play_channel_at(&st, &weak, real);
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_play_match(move |idx| {
            let target = lock(&st)
                .match_channels
                .get(idx.max(0) as usize)
                .copied()
                .flatten();
            match target {
                Some(i) => play_channel_at(&st, &weak, i),
                None => toast(&weak, "لا قناة مطابقة لهذه المباراة في القائمة بعد"),
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_refresh_sports(move || {
            load_live(&st, &weak);
            load_sports(&st, &weak, true);
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_refresh(move || refresh_account(&st, &weak));
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_logout(move || {
            {
                let mut s = lock(&st);
                s.session = None;
                s.addons.clear();
                s.persist();
                s.log("logged out");
            }
            if let Some(ui) = weak.upgrade() {
                ui.set_page(0);
                ui.set_account_line("دون حساب".into());
            }
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_save_keys(move || {
            let Some(ui) = weak.upgrade() else { return };
            let pairs = [
                ("tmdb", ui.get_tmdb_key().trim().to_string()),
                ("gemini", ui.get_gemini_key().trim().to_string()),
                ("simkl", ui.get_simkl_key().trim().to_string()),
                ("mdblist", ui.get_mdblist_key().trim().to_string()),
                ("youtube", ui.get_youtube_key().trim().to_string()),
            ];
            {
                let mut s = lock(&st);
                for (k, v) in pairs {
                    if v.is_empty() {
                        s.keys.remove(k);
                    } else {
                        s.keys.insert(k.to_string(), v);
                    }
                }
                if !s.keys.contains_key("simkl") {
                    s.keys.remove("simkl_token");
                }
                s.persist();
                let n = s.keys.len();
                s.log(format!("keys saved: {n}"));
            }
            ui.set_keys_state("حُفظت المفاتيح مشفّرة بمخزن مفاتيح الجهاز".into());
            toast(&weak, "حُفظت المفاتيح");
            refresh_account(&st, &weak);
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_simkl_pin(move || simkl_pin_link(&st, &weak));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_sync_trackers(move || {
            // save a freshly typed MDBList key before syncing
            if let Some(ui) = weak.upgrade() {
                let typed = ui.get_mdblist_key().trim().to_string();
                if !typed.is_empty() {
                    let mut s = lock(&st);
                    s.keys.insert("mdblist".to_string(), typed);
                    s.persist();
                }
            }
            sync_trackers(&st, &weak);
        });
    }
    {
        let st = st.clone();
        ui.on_set_legacy_vo(move |on| {
            let mut s = lock(&st);
            s.player.renderer = if on { "gpu".into() } else { "embed".into() };
            s.legacy_vo = on;
            s.persist();
            s.log(format!("legacy_vo={on}"));
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_ps_set(move |key, value| {
            {
                let mut s = lock(&st);
                if key.as_str() == "introdb_key" {
                    // Secret: Keystore blob via keys, never plain.
                    if value.trim().is_empty() || value.contains('•') {
                        // keep existing
                    } else {
                        s.keys.insert("introdb".to_string(), value.trim().to_string());
                    }
                } else {
                    s.player.set(key.as_str(), value.as_str());
                }
                s.legacy_vo = s.player.legacy_vo();
                s.persist();
                s.log(format!("player setting {key}={}", if key.as_str() == "introdb_key" { "***" } else { value.as_str() }));
            }
            sync_player_settings(&st);
            if let Some(ui) = weak.upgrade() {
                refresh_player_settings(&ui, &st);
                ui.set_legacy_vo(lock(&st).legacy_vo);
            }
        });
    }

    {
        let st = st.clone();
        ui.on_set_animated_bg(move |on| {
            let mut s = lock(&st);
            s.animated_bg = on;
            s.persist();
            s.log(format!("animated_bg={on}"));
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_alerts_enabled(move |on| {
            {
                let mut s = lock(&st);
                s.alerts_enabled = on;
                s.persist();
                s.log(format!("episode alerts enabled={on}"));
            }
            if on {
                // Permission is asked only here, on activation.
                bridge::alerts_request_permission();
            }
            apply_alerts(&st, &weak);
            toast(
                &weak,
                if on {
                    "فُعّلت تنبيهات الحلقات"
                } else {
                    "أُوقفت تنبيهات الحلقات وأُلغيت المجدولة"
                },
            );
            // No plan yet (fresh enable): collect dates now.
            if on && lock(&st).alerts_raw.is_empty() {
                refresh_account(&st, &weak);
            }
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_title_alerts(move |on| {
            let title = lock(&st).current.clone();
            let Some(title) = title else { return };
            {
                let mut s = lock(&st);
                let key = format!("{}:{}", title.typ, title.id);
                if on {
                    s.alerts_muted.remove(&key);
                } else {
                    s.alerts_muted.insert(key);
                }
                s.persist();
                s.log(format!("title alerts {}={on}", title.id));
            }
            apply_alerts(&st, &weak);
            toast(
                &weak,
                if on {
                    "فُعّلت تنبيهات حلقات هذا العمل"
                } else {
                    "أُوقفت تنبيهات حلقات هذا العمل"
                },
            );
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_copy_diag(move || {
            bridge::copy_text(&diag_text(&st));
            toast(&weak, "نُسخ تقرير التشخيص");
        });
    }
    {
        let st = st.clone();
        ui.on_share_diag(move || {
            bridge::share_text(&diag_text(&st));
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_open_entity(move |key| {
            let from = weak.upgrade().map(|ui| ui.get_page()).unwrap_or(8);
            open_entity(&st, &weak, key.to_string(), from);
        });
    }

    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_yt_search(move |q| {
            let q = q.trim().to_string();
            if q.is_empty() {
                set_yt_note(&weak, "تُكتب كلمة بحث أولًا، أو يُنقر «الرائج»");
                return;
            }
            load_yt(&st, &weak, Some(q));
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_yt_trending(move || load_yt(&st, &weak, None));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_yt_play(move |idx| play_yt(&st, &weak, idx.max(0) as usize));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_play_music(move |idx| play_music(&st, &weak, idx.max(0) as usize));
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_yt_enabled(move |on| {
            {
                let mut s = lock(&st);
                s.yt_enabled = on;
                s.persist();
                s.log(format!("youtube_enabled={on}"));
            }
            if on && lock(&st).yt_videos.is_empty() {
                load_yt(&st, &weak, None);
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_season_mode(move |mode| {
            {
                let mut s = lock(&st);
                s.season_mode = sanitize_season_mode(mode as i64);
                s.persist();
            }
            if let Some(ui) = weak.upgrade() {
                apply_season(&ui, &st);
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_set_season_manual(move |idx| {
            {
                let mut s = lock(&st);
                s.season_manual = sanitize_season(idx as i64);
                // Picking a season is a preview: switch to manual.
                s.season_mode = 2;
                s.persist();
            }
            if let Some(ui) = weak.upgrade() {
                apply_season(&ui, &st);
            }
        });
    }
    {
        let st = st.clone();
        let weak = weak.clone();
        ui.on_back(move || {
            let target = lock(&st).back_stack.pop().unwrap_or(1);
            if let Some(ui) = weak.upgrade() {
                ui.set_page(if target == 12 || target == 8 { target } else { 1 });
            }
        });
    }
}

/// Warm start: cached rows first, exit-reason check, then refresh.
pub fn start(ui: &AppWindow, st: &Shared) {
    let weak = ui.as_weak();
    {
        let mut s = lock(st);
        s.load_persisted();
        if let Some(cached) = store::cache_read("home") {
            s.rows = rows_from_json(&cached);
            s.index_titles();
            let n = s.rows.len();
            s.log(format!("cached home rows: {n}"));
        }
        if let Some(exit) = bridge::last_exit() {
            if let Some((kind, text)) = exit.split_once('\n') {
                if kind == "abnormal" {
                    s.exit_text = format!("سبب آخر إغلاق:\n{text}");
                    s.log("abnormal previous exit recorded");
                }
            }
        }
    }
    {
        lock(st).log("identity: dawn-dive single".to_string());
    }
    apply_season(ui, st);
    ui.set_legacy_vo(lock(st).legacy_vo);
    refresh_player_settings(ui, st);
    sync_player_settings(st);
    lock(st).log("player settings loaded mawj sections".to_string());
    ui.set_animated_bg(lock(st).animated_bg);
    ui.set_sources_page_enabled(lock(st).sources_page_enabled);
    {
        let dawn_static = !lock(st).animated_bg;
        lock(st).log(format!("dawn bg default static={dawn_static}"));
    }
    ui.set_yt_enabled(lock(st).yt_enabled);
    ui.set_alerts_enabled(lock(st).alerts_enabled);
    if lock(st).alerts_enabled {
        // Alarms survive in prefs; re-arm in case of reboot/update
        // paths the boot receiver missed. Fresh dates replace the
        // plan when the account refresh lands.
        bridge::alerts_rearm();
    }
    {
        let enabled = lock(st).alerts_enabled;
        let permission = bridge::alerts_permission();
        lock(st).log(format!(
            "episode alerts enabled={enabled} permission={permission}"
        ));
    }
    render_alerts_note(st, &weak);
    // Background reconciler (owner order): «انقضاضة الفجر» is
    // the fixed full-colour still behind EVERY page by default;
    // the falcon loop video is the opt-in alternative — one
    // surface, never recreated on navigation, content scrolls
    // over either. Only the player activity / hiding the app
    // pauses the video (Java activity lifecycle). The dawn
    // artwork in Slint covers the video until frames present.
    {
        let weak_bg = weak.clone();
        let st_tick = st.clone();
        let last = std::rc::Rc::new(std::cell::Cell::new(None::<bool>));
        let last_alerts_note = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(300),
            move || {
                let Some(ui) = weak_bg.upgrade() else { return };
                let page = ui.get_page();
                let active = ui.get_animated_bg();
                if last.get() != Some(active) {
                    last.set(Some(active));
                    bridge::home_bg_set_active(active);
                    crate::log_stage(&format!("sky bg desired active={active}"));
                }
                ui.set_bg_playing(active && bridge::home_bg_playing());
                // Seasonal layer follows the Riyadh date; a no-op
                // unless the applied season actually changed.
                apply_season(&ui, &st_tick);
                // Sports auto-refresh: only while the live page is
                // open; leaving it stops the periodic fetch.
                if page == 6 {
                    load_sports_auto(&st_tick, &weak_bg);
                }
                // Notification tap: open the episode's title once.
                if let Some((typ, id)) = bridge::poll_open_request() {
                    crate::log_stage(&format!("episode alert open: {typ}:{id}"));
                    lock(&st_tick).back_stack.push(1);
                    open_title(&st_tick, &weak_bg, id, typ);
                }
                // Keep the alerts state line honest after the
                // permission dialog resolves.
                if page == 7 {
                    let note = alerts_note(&st_tick);
                    if *last_alerts_note.borrow() != note {
                        *last_alerts_note.borrow_mut() = note.clone();
                        ui.set_alerts_note(note.into());
                    }
                }
            },
        );
        std::mem::forget(timer);
    }
    ui.set_account_line(account_line(st).into());
    let has_session = lock(st).session.is_some();
    let has_rows = !lock(st).rows.is_empty();
    let abnormal = !lock(st).exit_text.is_empty();
    if abnormal {
        ui.set_page(9);
        ui.set_diag_text(diag_text(st).into());
        ui.set_exit_text(lock(st).exit_text.clone().into());
    } else if has_session {
        ui.set_page(1);
    } else {
        // NuvioMobile gates on AuthState: no session means the
        // login screen, cached rows never bypass it (that bypass
        // is why the owner saw «دون حساب» without a login prompt).
        // Guest entry stays an explicit tap on the login page.
        ui.set_page(0);
    }
    if has_rows {
        render_rows(st, &weak);
    }
    if has_session {
        refresh_account(st, &weak);
    } else {
        sync_trackers(st, &weak);
    }
}
