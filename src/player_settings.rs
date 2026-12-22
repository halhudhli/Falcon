//! Player settings, Mawj reference §12: sections, order and
//! defaults. Every value here is applied by the player (Java/mpv)
//! or by the source picker (Rust); nothing is a dead switch.
//! Persisted as one JSON object in falcon.json and handed to
//! PlayerActivity as a JSON intent extra on every launch.

use serde_json::{json, Value};

#[derive(Clone, Debug)]
pub struct PlayerSettings {
    // 1. نوع المشغل
    pub old_shape: bool,
    pub loading_ui: bool,
    pub loading_stages: bool,
    pub pause_details: bool,
    pub content_warnings: bool,
    pub movie_recommendations: bool,
    pub mini_player: bool,
    pub private_viewing: bool,
    pub player_type: String, // internal | external
    pub external_app: String, // default | vlc | mx
    pub send_subs_external: bool,
    pub send_skip_external: bool,
    pub seek_thumbnails: bool,
    pub touch_gestures: bool,
    pub swipe_seek: bool,
    pub hold_speed: bool,
    pub hold_speed_value: f64,
    pub skip_back: i64,
    pub skip_forward: i64,
    // 2. الترجمة والصوت
    pub audio_lang: String,
    pub audio_lang2: String,
    pub sub_lang: String,
    pub sub_lang2: String,
    pub strip_sdh: bool,
    pub forced_subs: bool,
    pub preferred_only: bool,
    pub sub_on_rewind: bool,
    pub sub_on_mute: bool,
    // 3. عرض الترجمة
    pub sub_size_sp: i64,
    pub sub_bottom: i64,
    pub sub_bold: bool,
    pub sub_font: String,
    pub sub_color: String,
    pub sub_back: String,
    pub sub_outline: bool,
    pub sub_outline_color: String,
    pub sub_shadow: bool,
    pub sub_shadow_strength: i64,
    pub libass_ass: bool,
    pub libass_mode: String,
    pub libass_mpv: bool,
    // 5. اختيار المصدر (4. تورنت P2P غير متوفر في Falcon بعد)
    pub reuse_last_link: bool,
    pub reuse_period: String, // hour | day | week | always
    // 6. التشغيل التلقائي للمصادر
    pub auto_source: String, // manual | first | regex
    pub auto_pattern: String,
    pub auto_scope: String, // all | addons | extensions
    pub auto_addons: String,
    pub auto_extensions: String,
    // 7. فك الترميز
    pub engine: String, // auto | libmpv | exoplayer
    pub renderer: String, // embed | gpu | gpu-next
    pub hwdec: bool,
    pub yuv420p: bool,
    pub custom_buffer: bool,
    pub buf_min: i64,
    pub buf_max: i64,
    pub buf_start: i64,
    pub buf_stall: i64,
    pub buf_back: i64,
    pub buf_target: i64,
    pub disk_cache: String, // off | auto | manual
    pub disk_cache_size: i64,
    // 9. مقاطع التخطي
    pub skip_intro: bool,
    pub auto_skip: String, // all | intro | none
    pub anime_skip: bool,
    pub anime_client_id: String,
    pub submit_skip: bool,
    // 10. الحلقة التالية
    pub next_autoplay: bool,
    pub next_fallback: bool,
    pub binge_pref: bool,
    pub binge_save: bool,
    pub prefetch_next: bool,
    pub next_mode: String, // percent | minutes
    pub next_percent: i64,
    pub next_minutes: i64,
}

impl Default for PlayerSettings {
    fn default() -> Self {
        PlayerSettings {
            old_shape: false,
            loading_ui: true,
            loading_stages: true,
            pause_details: true,
            content_warnings: true,
            movie_recommendations: true,
            mini_player: true,
            private_viewing: false,
            player_type: "internal".into(),
            external_app: "default".into(),
            send_subs_external: false,
            send_skip_external: false,
            seek_thumbnails: true,
            touch_gestures: true,
            swipe_seek: true,
            hold_speed: true,
            hold_speed_value: 2.0,
            skip_back: 10,
            skip_forward: 10,
            audio_lang: "ar".into(),
            audio_lang2: "none".into(),
            // Mawj default is NONE; Falcon is Arabic-first, so the
            // default stays Arabic and «تلقائي» is the NONE choice.
            sub_lang: "ar".into(),
            sub_lang2: "none".into(),
            strip_sdh: false,
            forced_subs: false,
            preferred_only: false,
            sub_on_rewind: true,
            sub_on_mute: true,
            sub_size_sp: 18,
            sub_bottom: 20,
            sub_bold: false,
            sub_font: "sans".into(),
            sub_color: "white".into(),
            sub_back: "transparent".into(),
            sub_outline: true,
            sub_outline_color: "black".into(),
            sub_shadow: false,
            sub_shadow_strength: 2,
            libass_ass: true,
            libass_mode: "auto".into(),
            libass_mpv: true,
            reuse_last_link: true,
            reuse_period: "day".into(),
            auto_source: "manual".into(),
            auto_pattern: String::new(),
            auto_scope: "all".into(),
            auto_addons: String::new(),
            auto_extensions: String::new(),
            engine: "auto".into(),
            renderer: "embed".into(),
            hwdec: true,
            yuv420p: false,
            custom_buffer: false,
            buf_min: 50,
            buf_max: 50,
            buf_start: 3,
            buf_stall: 5,
            buf_back: 10,
            buf_target: 256,
            disk_cache: "off".into(),
            disk_cache_size: 512,
            skip_intro: true,
            auto_skip: "all".into(),
            anime_skip: false,
            anime_client_id: String::new(),
            submit_skip: false,
            next_autoplay: false,
            next_fallback: true,
            binge_pref: true,
            binge_save: false,
            prefetch_next: false,
            next_mode: "percent".into(),
            next_percent: 99,
            next_minutes: 2,
        }
    }
}

fn b(v: &Value, k: &str, d: bool) -> bool {
    v[k].as_bool().unwrap_or(d)
}
fn i(v: &Value, k: &str, d: i64) -> i64 {
    v[k].as_i64().unwrap_or(d)
}
fn s(v: &Value, k: &str, d: &str) -> String {
    v[k].as_str().unwrap_or(d).to_string()
}

impl PlayerSettings {
    pub fn from_json(v: &Value) -> PlayerSettings {
        let d = PlayerSettings::default();
        PlayerSettings {
            old_shape: b(v, "old_shape", d.old_shape),
            loading_ui: b(v, "loading_ui", d.loading_ui),
            loading_stages: b(v, "loading_stages", d.loading_stages),
            pause_details: b(v, "pause_details", d.pause_details),
            content_warnings: b(v, "content_warnings", d.content_warnings),
            movie_recommendations: b(v, "movie_recommendations", d.movie_recommendations),
            mini_player: b(v, "mini_player", d.mini_player),
            private_viewing: b(v, "private_viewing", d.private_viewing),
            player_type: s(v, "player_type", &d.player_type),
            external_app: s(v, "external_app", &d.external_app),
            send_subs_external: b(v, "send_subs_external", d.send_subs_external),
            send_skip_external: b(v, "send_skip_external", d.send_skip_external),
            seek_thumbnails: b(v, "seek_thumbnails", d.seek_thumbnails),
            touch_gestures: b(v, "touch_gestures", d.touch_gestures),
            swipe_seek: b(v, "swipe_seek", d.swipe_seek),
            hold_speed: b(v, "hold_speed", d.hold_speed),
            hold_speed_value: v["hold_speed_value"].as_f64().unwrap_or(d.hold_speed_value),
            skip_back: i(v, "skip_back", d.skip_back),
            skip_forward: i(v, "skip_forward", d.skip_forward),
            audio_lang: s(v, "audio_lang", &d.audio_lang),
            audio_lang2: s(v, "audio_lang2", &d.audio_lang2),
            sub_lang: s(v, "sub_lang", &d.sub_lang),
            sub_lang2: s(v, "sub_lang2", &d.sub_lang2),
            strip_sdh: b(v, "strip_sdh", d.strip_sdh),
            forced_subs: b(v, "forced_subs", d.forced_subs),
            preferred_only: b(v, "preferred_only", d.preferred_only),
            sub_on_rewind: b(v, "sub_on_rewind", d.sub_on_rewind),
            sub_on_mute: b(v, "sub_on_mute", d.sub_on_mute),
            sub_size_sp: i(v, "sub_size_sp", d.sub_size_sp),
            sub_bottom: i(v, "sub_bottom", d.sub_bottom),
            sub_bold: b(v, "sub_bold", d.sub_bold),
            sub_font: s(v, "sub_font", &d.sub_font),
            sub_color: s(v, "sub_color", &d.sub_color),
            sub_back: s(v, "sub_back", &d.sub_back),
            sub_outline: b(v, "sub_outline", d.sub_outline),
            sub_outline_color: s(v, "sub_outline_color", &d.sub_outline_color),
            sub_shadow: b(v, "sub_shadow", d.sub_shadow),
            sub_shadow_strength: i(v, "sub_shadow_strength", d.sub_shadow_strength),
            libass_ass: b(v, "libass_ass", d.libass_ass),
            libass_mode: s(v, "libass_mode", &d.libass_mode),
            libass_mpv: b(v, "libass_mpv", d.libass_mpv),
            reuse_last_link: b(v, "reuse_last_link", d.reuse_last_link),
            reuse_period: s(v, "reuse_period", &d.reuse_period),
            auto_source: s(v, "auto_source", &d.auto_source),
            auto_pattern: s(v, "auto_pattern", &d.auto_pattern),
            auto_scope: s(v, "auto_scope", &d.auto_scope),
            auto_addons: s(v, "auto_addons", &d.auto_addons),
            auto_extensions: s(v, "auto_extensions", &d.auto_extensions),
            engine: s(v, "engine", &d.engine),
            renderer: s(v, "renderer", &d.renderer),
            hwdec: b(v, "hwdec", d.hwdec),
            yuv420p: b(v, "yuv420p", d.yuv420p),
            custom_buffer: b(v, "custom_buffer", d.custom_buffer),
            buf_min: i(v, "buf_min", d.buf_min),
            buf_max: i(v, "buf_max", d.buf_max),
            buf_start: i(v, "buf_start", d.buf_start),
            buf_stall: i(v, "buf_stall", d.buf_stall),
            buf_back: i(v, "buf_back", d.buf_back),
            buf_target: i(v, "buf_target", d.buf_target),
            disk_cache: s(v, "disk_cache", &d.disk_cache),
            disk_cache_size: i(v, "disk_cache_size", d.disk_cache_size),
            skip_intro: b(v, "skip_intro", d.skip_intro),
            auto_skip: s(v, "auto_skip", &d.auto_skip),
            anime_skip: b(v, "anime_skip", d.anime_skip),
            anime_client_id: s(v, "anime_client_id", &d.anime_client_id),
            submit_skip: b(v, "submit_skip", d.submit_skip),
            next_autoplay: b(v, "next_autoplay", d.next_autoplay),
            next_fallback: b(v, "next_fallback", d.next_fallback),
            binge_pref: b(v, "binge_pref", d.binge_pref),
            binge_save: b(v, "binge_save", d.binge_save),
            prefetch_next: b(v, "prefetch_next", d.prefetch_next),
            next_mode: s(v, "next_mode", &d.next_mode),
            next_percent: i(v, "next_percent", d.next_percent),
            next_minutes: i(v, "next_minutes", d.next_minutes),
        }
    }

    pub fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        m.insert("old_shape".into(), json!(self.old_shape));
        m.insert("loading_ui".into(), json!(self.loading_ui));
        m.insert("loading_stages".into(), json!(self.loading_stages));
        m.insert("pause_details".into(), json!(self.pause_details));
        m.insert("content_warnings".into(), json!(self.content_warnings));
        m.insert("movie_recommendations".into(), json!(self.movie_recommendations));
        m.insert("mini_player".into(), json!(self.mini_player));
        m.insert("private_viewing".into(), json!(self.private_viewing));
        m.insert("player_type".into(), json!(self.player_type));
        m.insert("external_app".into(), json!(self.external_app));
        m.insert("send_subs_external".into(), json!(self.send_subs_external));
        m.insert("send_skip_external".into(), json!(self.send_skip_external));
        m.insert("seek_thumbnails".into(), json!(self.seek_thumbnails));
        m.insert("touch_gestures".into(), json!(self.touch_gestures));
        m.insert("swipe_seek".into(), json!(self.swipe_seek));
        m.insert("hold_speed".into(), json!(self.hold_speed));
        m.insert("hold_speed_value".into(), json!(self.hold_speed_value));
        m.insert("skip_back".into(), json!(self.skip_back));
        m.insert("skip_forward".into(), json!(self.skip_forward));
        m.insert("audio_lang".into(), json!(self.audio_lang));
        m.insert("audio_lang2".into(), json!(self.audio_lang2));
        m.insert("sub_lang".into(), json!(self.sub_lang));
        m.insert("sub_lang2".into(), json!(self.sub_lang2));
        m.insert("strip_sdh".into(), json!(self.strip_sdh));
        m.insert("forced_subs".into(), json!(self.forced_subs));
        m.insert("preferred_only".into(), json!(self.preferred_only));
        m.insert("sub_on_rewind".into(), json!(self.sub_on_rewind));
        m.insert("sub_on_mute".into(), json!(self.sub_on_mute));
        m.insert("sub_size_sp".into(), json!(self.sub_size_sp));
        m.insert("sub_bottom".into(), json!(self.sub_bottom));
        m.insert("sub_bold".into(), json!(self.sub_bold));
        m.insert("sub_font".into(), json!(self.sub_font));
        m.insert("sub_color".into(), json!(self.sub_color));
        m.insert("sub_back".into(), json!(self.sub_back));
        m.insert("sub_outline".into(), json!(self.sub_outline));
        m.insert("sub_outline_color".into(), json!(self.sub_outline_color));
        m.insert("sub_shadow".into(), json!(self.sub_shadow));
        m.insert("sub_shadow_strength".into(), json!(self.sub_shadow_strength));
        m.insert("libass_ass".into(), json!(self.libass_ass));
        m.insert("libass_mode".into(), json!(self.libass_mode));
        m.insert("libass_mpv".into(), json!(self.libass_mpv));
        m.insert("reuse_last_link".into(), json!(self.reuse_last_link));
        m.insert("reuse_period".into(), json!(self.reuse_period));
        m.insert("auto_source".into(), json!(self.auto_source));
        m.insert("auto_pattern".into(), json!(self.auto_pattern));
        m.insert("auto_scope".into(), json!(self.auto_scope));
        m.insert("auto_addons".into(), json!(self.auto_addons));
        m.insert("auto_extensions".into(), json!(self.auto_extensions));
        m.insert("engine".into(), json!(self.engine));
        m.insert("renderer".into(), json!(self.renderer));
        m.insert("hwdec".into(), json!(self.hwdec));
        m.insert("yuv420p".into(), json!(self.yuv420p));
        m.insert("custom_buffer".into(), json!(self.custom_buffer));
        m.insert("buf_min".into(), json!(self.buf_min));
        m.insert("buf_max".into(), json!(self.buf_max));
        m.insert("buf_start".into(), json!(self.buf_start));
        m.insert("buf_stall".into(), json!(self.buf_stall));
        m.insert("buf_back".into(), json!(self.buf_back));
        m.insert("buf_target".into(), json!(self.buf_target));
        m.insert("disk_cache".into(), json!(self.disk_cache));
        m.insert("disk_cache_size".into(), json!(self.disk_cache_size));
        m.insert("skip_intro".into(), json!(self.skip_intro));
        m.insert("auto_skip".into(), json!(self.auto_skip));
        m.insert("anime_skip".into(), json!(self.anime_skip));
        m.insert("anime_client_id".into(), json!(self.anime_client_id));
        m.insert("submit_skip".into(), json!(self.submit_skip));
        m.insert("next_autoplay".into(), json!(self.next_autoplay));
        m.insert("next_fallback".into(), json!(self.next_fallback));
        m.insert("binge_pref".into(), json!(self.binge_pref));
        m.insert("binge_save".into(), json!(self.binge_save));
        m.insert("prefetch_next".into(), json!(self.prefetch_next));
        m.insert("next_mode".into(), json!(self.next_mode));
        m.insert("next_percent".into(), json!(self.next_percent));
        m.insert("next_minutes".into(), json!(self.next_minutes));
        Value::Object(m)
    }
    /// Legacy vo path (gpu + mediacodec-copy) is the renderer choice.
    pub fn legacy_vo(&self) -> bool {
        self.renderer != "embed"
    }

    /// Apply one UI change: bool "0"/"1", choice "cycle", text value.
    pub fn set(&mut self, key: &str, value: &str) {
        let on = value == "1";
        match key {
            "old_shape" => self.old_shape = on,
            "loading_ui" => self.loading_ui = on,
            "loading_stages" => self.loading_stages = on,
            "pause_details" => self.pause_details = on,
            "content_warnings" => self.content_warnings = on,
            "movie_recommendations" => self.movie_recommendations = on,
            "mini_player" => self.mini_player = on,
            "private_viewing" => self.private_viewing = on,
            "send_subs_external" => self.send_subs_external = on,
            "send_skip_external" => self.send_skip_external = on,
            "seek_thumbnails" => self.seek_thumbnails = on,
            "touch_gestures" => self.touch_gestures = on,
            "swipe_seek" => self.swipe_seek = on,
            "hold_speed" => self.hold_speed = on,
            "strip_sdh" => self.strip_sdh = on,
            "forced_subs" => self.forced_subs = on,
            "preferred_only" => self.preferred_only = on,
            "sub_on_rewind" => self.sub_on_rewind = on,
            "sub_on_mute" => self.sub_on_mute = on,
            "sub_bold" => self.sub_bold = on,
            "sub_outline" => self.sub_outline = on,
            "sub_shadow" => self.sub_shadow = on,
            "libass_ass" => self.libass_ass = on,
            "libass_mpv" => self.libass_mpv = on,
            "reuse_last_link" => self.reuse_last_link = on,
            "hwdec" => self.hwdec = on,
            "yuv420p" => self.yuv420p = on,
            "custom_buffer" => self.custom_buffer = on,
            "skip_intro" => self.skip_intro = on,
            "anime_skip" => self.anime_skip = on,
            "submit_skip" => self.submit_skip = on,
            "next_autoplay" => self.next_autoplay = on,
            "next_fallback" => self.next_fallback = on,
            "binge_pref" => self.binge_pref = on,
            "binge_save" => self.binge_save = on,
            "prefetch_next" => self.prefetch_next = on,
            "player_type" => cycle(&mut self.player_type, &["internal", "external"]),
            "external_app" => cycle(&mut self.external_app, &["default", "vlc", "mx"]),
            "hold_speed_value" => {
                self.hold_speed_value = match self.hold_speed_value {
                    x if x < 1.75 => 2.0,
                    x if x < 2.25 => 2.5,
                    x if x < 2.75 => 3.0,
                    _ => 1.5,
                }
            }
            "skip_back" => cycle_i(&mut self.skip_back, &[5, 10, 15, 30]),
            "skip_forward" => cycle_i(&mut self.skip_forward, &[5, 10, 15, 30]),
            "audio_lang" => cycle(&mut self.audio_lang, LANGS),
            "audio_lang2" => cycle(&mut self.audio_lang2, LANGS2),
            "sub_lang" => cycle(&mut self.sub_lang, LANGS),
            "sub_lang2" => cycle(&mut self.sub_lang2, LANGS2),
            "sub_size_sp" => cycle_i(&mut self.sub_size_sp, &[14, 16, 18, 20, 22, 24, 28]),
            "sub_bottom" => cycle_i(&mut self.sub_bottom, &[0, 10, 20, 30, 40, 50]),
            "sub_font" => cycle(&mut self.sub_font, &["sans", "serif", "mono"]),
            "sub_color" => cycle(&mut self.sub_color, &["white", "yellow", "cyan", "green"]),
            "sub_back" => cycle(&mut self.sub_back, &["transparent", "black50", "black"]),
            "sub_outline_color" => {
                cycle(&mut self.sub_outline_color, &["black", "white", "yellow"])
            }
            "sub_shadow_strength" => cycle_i(&mut self.sub_shadow_strength, &[1, 2, 3]),
            "libass_mode" => cycle(&mut self.libass_mode, &["auto", "scale", "force"]),
            "reuse_period" => {
                cycle(&mut self.reuse_period, &["hour", "day", "week", "always"])
            }
            "auto_source" => cycle(&mut self.auto_source, &["manual", "first", "regex"]),
            "auto_scope" => cycle(&mut self.auto_scope, &["all", "addons", "extensions"]),
            "engine" => cycle(&mut self.engine, &["auto", "libmpv", "exoplayer"]),
            "renderer" => cycle(&mut self.renderer, &["embed", "gpu", "gpu-next"]),
            "buf_min" => cycle_i(&mut self.buf_min, &[10, 30, 50, 90]),
            "buf_max" => cycle_i(&mut self.buf_max, &[10, 30, 50, 90]),
            "buf_start" => cycle_i(&mut self.buf_start, &[1, 3, 5, 10]),
            "buf_stall" => cycle_i(&mut self.buf_stall, &[1, 3, 5, 10]),
            "buf_back" => cycle_i(&mut self.buf_back, &[0, 10, 30, 60]),
            "buf_target" => cycle_i(&mut self.buf_target, &[64, 128, 256, 512]),
            "disk_cache" => cycle(&mut self.disk_cache, &["off", "auto", "manual"]),
            "disk_cache_size" => cycle_i(&mut self.disk_cache_size, &[256, 512, 1024, 2048]),
            "auto_skip" => cycle(&mut self.auto_skip, &["all", "intro", "none"]),
            "next_mode" => cycle(&mut self.next_mode, &["percent", "minutes"]),
            "next_percent" => cycle_i(&mut self.next_percent, &[90, 95, 97, 99]),
            "next_minutes" => cycle_i(&mut self.next_minutes, &[1, 2, 3, 5]),
            "auto_pattern" => self.auto_pattern = value.to_string(),
            "auto_addons" => self.auto_addons = value.to_string(),
            "auto_extensions" => self.auto_extensions = value.to_string(),
            "anime_client_id" => self.anime_client_id = value.to_string(),
            _ => {}
        }
    }

    /// Arabic label for a choice value, shown on the row.
    pub fn label(&self, key: &str) -> String {
        match key {
            "player_type" => pick(&self.player_type, &[("internal", "داخلي"), ("external", "خارجي")]),
            "external_app" => pick(&self.external_app, &[("default", "افتراضي النظام"), ("vlc", "VLC"), ("mx", "MX Player")]),
            "hold_speed_value" => format!("×{}", trim_num(self.hold_speed_value)),
            "skip_back" => format!("{} ثوانٍ", self.skip_back),
            "skip_forward" => format!("{} ثوانٍ", self.skip_forward),
            "audio_lang" => lang_label(&self.audio_lang),
            "audio_lang2" => lang_label(&self.audio_lang2),
            "sub_lang" => lang_label(&self.sub_lang),
            "sub_lang2" => lang_label(&self.sub_lang2),
            "sub_size_sp" => format!("{}", self.sub_size_sp),
            "sub_bottom" => format!("{}", self.sub_bottom),
            "sub_font" => pick(&self.sub_font, &[("sans", "افتراضي"), ("serif", "نسخي"), ("mono", "ثابت العرض")]),
            "sub_color" => pick(&self.sub_color, &[("white", "أبيض"), ("yellow", "أصفر"), ("cyan", "سماوي"), ("green", "أخضر")]),
            "sub_back" => pick(&self.sub_back, &[("transparent", "شفافة"), ("black50", "سوداء نصف شفافة"), ("black", "سوداء")]),
            "sub_outline_color" => pick(&self.sub_outline_color, &[("black", "أسود"), ("white", "أبيض"), ("yellow", "أصفر")]),
            "sub_shadow_strength" => format!("{}", self.sub_shadow_strength),
            "libass_mode" => pick(&self.libass_mode, &[("auto", "تلقائي"), ("scale", "تحجيم"), ("force", "فرض النمط")]),
            "reuse_period" => pick(&self.reuse_period, &[("hour", "ساعة"), ("day", "يوم"), ("week", "أسبوع"), ("always", "دائمًا")]),
            "auto_source" => pick(&self.auto_source, &[("manual", "يدوي"), ("first", "أول مصدر جيد"), ("regex", "نمط Regex")]),
            "auto_scope" => pick(&self.auto_scope, &[("all", "كل المصادر"), ("addons", "إضافات محددة"), ("extensions", "ملحقات محددة")]),
            "engine" => pick(&self.engine, &[("auto", "تلقائي"), ("libmpv", "libmpv"), ("exoplayer", "ExoPlayer")]),
            "renderer" => pick(&self.renderer, &[("embed", "mediacodec_embed"), ("gpu", "gpu"), ("gpu-next", "gpu-next")]),
            "buf_min" => format!("{} ثانية", self.buf_min),
            "buf_max" => format!("{} ثانية", self.buf_max),
            "buf_start" => format!("{} ثوانٍ", self.buf_start),
            "buf_stall" => format!("{} ثوانٍ", self.buf_stall),
            "buf_back" => format!("{} ثانية", self.buf_back),
            "buf_target" => format!("{} MB", self.buf_target),
            "disk_cache" => pick(&self.disk_cache, &[("off", "موقوفة"), ("auto", "تلقائي الحجم"), ("manual", "حجم محدد")]),
            "disk_cache_size" => format!("{} MB", self.disk_cache_size),
            "auto_skip" => pick(&self.auto_skip, &[("all", "كل المقاطع"), ("intro", "المقدمة فقط"), ("none", "لا تخطٍّ تلقائي")]),
            "next_mode" => pick(&self.next_mode, &[("percent", "نسبة من الحلقة"), ("minutes", "دقائق قبل النهاية")]),
            "next_percent" => format!("{}%", self.next_percent),
            "next_minutes" => format!("{} دقيقة", self.next_minutes),
            _ => String::new(),
        }
    }

    /// Reuse-last-link lifetime in seconds (0 = always).
    pub fn reuse_ttl_secs(&self) -> i64 {
        match self.reuse_period.as_str() {
            "hour" => 3600,
            "week" => 7 * 86400,
            "always" => 0,
            _ => 86400,
        }
    }
}

const LANGS: &[&str] = &["ar", "en", "ja", "ko", "fr", "es", "none"];
const LANGS2: &[&str] = &["none", "ar", "en", "ja", "ko", "fr", "es"];

fn cycle(cur: &mut String, options: &[&str]) {
    let idx = options.iter().position(|o| *o == cur.as_str()).unwrap_or(0);
    *cur = options[(idx + 1) % options.len()].to_string();
}
fn cycle_i(cur: &mut i64, options: &[i64]) {
    let idx = options.iter().position(|o| o == cur).unwrap_or(0);
    *cur = options[(idx + 1) % options.len()];
}
fn pick(cur: &str, pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .find(|(k, _)| *k == cur)
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| cur.to_string())
}
fn lang_label(code: &str) -> String {
    pick(
        code,
        &[
            ("ar", "العربية"),
            ("en", "الإنجليزية"),
            ("ja", "اليابانية"),
            ("ko", "الكورية"),
            ("fr", "الفرنسية"),
            ("es", "الإسبانية"),
            ("none", "تلقائي"),
        ],
    )
}
fn trim_num(x: f64) -> String {
    if x == x.floor() {
        format!("{}", x as i64)
    } else {
        format!("{x}")
    }
}

/// Wildcard pattern match for auto-source Regex mode: `*` matches
/// any run, case-insensitive, whole-label. No regex crate is
/// bundled; the row says «نمط» and this is the honest subset.
pub fn pattern_matches(pattern: &str, text: &str) -> bool {
    let p = pattern.trim().to_lowercase();
    if p.is_empty() {
        return false;
    }
    let t = text.to_lowercase();
    if !p.contains('*') {
        return t.contains(&p);
    }
    let mut rest = t.as_str();
    for (idx, part) in p.split('*').enumerate() {
        if part.is_empty() {
            continue;
        }
        match rest.find(part) {
            Some(pos) => {
                if idx == 0 && pos != 0 {
                    return false;
                }
                rest = &rest[pos + part.len()..];
            }
            None => return false,
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_mawj_reference() {
        let d = PlayerSettings::default();
        assert!(d.loading_ui && d.loading_stages && d.pause_details);
        assert!(d.content_warnings && d.movie_recommendations && d.mini_player);
        assert!(!d.private_viewing && !d.old_shape);
        assert_eq!(d.skip_back, 10);
        assert_eq!(d.skip_forward, 10);
        assert_eq!(d.hold_speed_value, 2.0);
        assert_eq!(d.sub_size_sp, 18);
        assert_eq!(d.sub_bottom, 20);
        assert!(!d.custom_buffer);
        assert_eq!((d.buf_min, d.buf_max, d.buf_start, d.buf_back, d.buf_target), (50, 50, 3, 10, 256));
        assert!(d.skip_intro && d.binge_pref && d.next_fallback);
        assert!(!d.next_autoplay && !d.prefetch_next && !d.binge_save);
        assert_eq!(d.next_percent, 99);
        assert_eq!(d.next_minutes, 2);
        assert_eq!(d.engine, "auto");
        assert_eq!(d.auto_source, "manual");
    }

    #[test]
    fn json_roundtrip_and_cycle() {
        let mut ps = PlayerSettings::default();
        ps.set("skip_back", "cycle");
        assert_eq!(ps.skip_back, 15);
        ps.set("private_viewing", "1");
        assert!(ps.private_viewing);
        ps.set("renderer", "cycle");
        assert!(ps.legacy_vo());
        let back = PlayerSettings::from_json(&ps.to_json());
        assert_eq!(back.skip_back, 15);
        assert!(back.private_viewing);
        assert_eq!(back.renderer, "gpu");
        assert_eq!(back.label("renderer"), "gpu");
    }

    #[test]
    fn pattern_subset() {
        assert!(pattern_matches("1080p", "Addon 1080p WEB"));
        assert!(pattern_matches("*4k*arabic*", "x 4K y Arabic z"));
        assert!(!pattern_matches("4k*", "x 4K"));
        assert!(!pattern_matches("", "anything"));
    }
}
