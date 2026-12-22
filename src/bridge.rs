//! JNI bridge to the thin Java layer: player launch, Keystore
//! encryption, exit-reason reader, copy/share. Small calls only.

#[cfg(target_os = "android")]
pub use android::*;
#[cfg(not(target_os = "android"))]
pub use stub::*;

#[cfg(target_os = "android")]
mod android {
    use std::sync::Mutex;

    pub static VM: Mutex<Option<usize>> = Mutex::new(None);
    pub static ACTIVITY: Mutex<Option<usize>> = Mutex::new(None);
    /// Player settings JSON (Mawj §12), refreshed on load/change;
    /// every launch carries it to PlayerActivity.
    pub static PLAYER_SETTINGS: Mutex<String> = Mutex::new(String::new());

    pub fn set_player_settings(json: &str) {
        *PLAYER_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()) = json.to_string();
    }

    fn with_env<F: FnOnce(&mut jni::JNIEnv, &jni::objects::JObject)>(f: F) {
        let vm_ptr = *VM.lock().unwrap_or_else(|e| e.into_inner());
        let act_ptr = *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(vm), Some(act)) = (vm_ptr, act_ptr) {
            unsafe {
                let Ok(vm) = jni::JavaVM::from_raw(vm as *mut jni::sys::JavaVM) else {
                    return;
                };
                if let Ok(mut env) = vm.attach_current_thread() {
                    let activity = jni::objects::JObject::from_raw(act as jni::sys::jobject);
                    f(&mut env, &activity);
                    std::mem::forget(activity);
                };
            }
        }
    }

    pub fn play(url: &str, title: &str, headers: &str, subs: &str, start_secs: f64, legacy_vo: bool, meta: &str, sources: &str) {
        let clean = |t: &str| t.replace('\0', "");
        let (url, title, headers, subs, meta, sources) =
            (clean(url), clean(title), clean(headers), clean(subs), clean(meta), clean(sources));
        let psettings = PLAYER_SETTINGS.lock().unwrap_or_else(|e| e.into_inner()).clone();
        with_env(|env, activity| {
            let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.PlayerActivity") else {
                return;
            };
            let Ok(intent_cls) = env.find_class("android/content/Intent") else {
                return;
            };
            let Ok(intent) = env.new_object(
                &intent_cls,
                "(Landroid/content/Context;Ljava/lang/Class;)V",
                &[
                    jni::objects::JValue::Object(activity),
                    jni::objects::JValue::Object(&cls),
                ],
            ) else {
                return;
            };
            for (k, v) in [
                ("url", url.as_str()),
                ("title", title.as_str()),
                ("headers", headers.as_str()),
                ("subtitles", subs.as_str()),
                ("meta", meta.as_str()),
                ("sources", sources.as_str()),
                ("psettings", psettings.as_str()),
            ] {
                let (Ok(jk), Ok(jv)) = (env.new_string(k), env.new_string(v)) else {
                    return;
                };
                let _ = env.call_method(
                    &intent,
                    "putExtra",
                    "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/Intent;",
                    &[
                        jni::objects::JValue::Object(&jk),
                        jni::objects::JValue::Object(&jv),
                    ],
                );
            }
            if let Ok(jk) = env.new_string("legacy_vo") {
                let _ = env.call_method(
                    &intent,
                    "putExtra",
                    "(Ljava/lang/String;Z)Landroid/content/Intent;",
                    &[
                        jni::objects::JValue::Object(&jk),
                        jni::objects::JValue::Bool(legacy_vo as u8),
                    ],
                );
            }
            if let Ok(jk) = env.new_string("start") {
                let _ = env.call_method(
                    &intent,
                    "putExtra",
                    "(Ljava/lang/String;D)Landroid/content/Intent;",
                    &[
                        jni::objects::JValue::Object(&jk),
                        jni::objects::JValue::Double(start_secs),
                    ],
                );
            }
            let _ = env.call_method(
                activity,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[jni::objects::JValue::Object(&intent)],
            );
            let _ = env.exception_clear();
        });
    }

    /// Animated home background (HomeBg.java): MediaPlayer surface
    /// behind Slint, active only on the home page with the setting
    /// on. Java also pauses it on activity pause (player/hidden).
    /// Load an app class through the activity's class loader:
    /// JNI FindClass on an attached native thread only sees the
    /// system loader and silently misses app classes (run #235:
    /// no Java log at all from HomeBg).
    fn app_class<'a>(
        env: &mut jni::JNIEnv<'a>,
        activity: &jni::objects::JObject,
        name: &str,
    ) -> Option<jni::objects::JClass<'a>> {
        let loader = env
            .call_method(activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .ok()?
            .l()
            .ok()?;
        let jname = env.new_string(name).ok()?;
        let cls = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[jni::objects::JValue::Object(&jname)],
            )
            .ok()?
            .l()
            .ok()?;
        if cls.is_null() {
            None
        } else {
            Some(jni::objects::JClass::from(cls))
        }
    }

    pub fn home_bg_set_active(active: bool) {
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.HomeBg") {
                let _ = env.call_static_method(
                    &cls,
                    "setActive",
                    "(Landroid/app/Activity;Z)V",
                    &[
                        jni::objects::JValue::Object(activity),
                        jni::objects::JValue::Bool(active as u8),
                    ],
                );
            }
            let _ = env.exception_clear();
        });
    }

    pub fn home_bg_playing() -> bool {
        let mut out = false;
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.HomeBg") {
                if let Ok(v) = env.call_static_method(&cls, "isPlaying", "()Z", &[]) {
                    out = v.z().unwrap_or(false);
                }
            }
            let _ = env.exception_clear();
        });
        out
    }


    /// Episode alerts (EpisodeAlerts.java): AlarmManager schedule,
    /// periodic check, notification permission, and the open-title
    /// request a notification tap leaves in the activity intent.
    pub fn alerts_schedule(plan_json: &str) {
        alerts_call("schedule", Some(plan_json));
    }
    pub fn alerts_cancel() {
        alerts_call("cancelAll", None);
    }
    pub fn alerts_rearm() {
        alerts_call("rearm", None);
    }
    pub fn alerts_request_permission() {
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.EpisodeAlerts") {
                let _ = env.call_static_method(
                    &cls,
                    "requestPermission",
                    "(Landroid/app/Activity;)V",
                    &[jni::objects::JValue::Object(activity)],
                );
            }
            let _ = env.exception_clear();
        });
    }
    pub fn alerts_permission() -> bool {
        let mut out = false;
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.EpisodeAlerts") {
                if let Ok(v) = env.call_static_method(
                    &cls,
                    "permissionGranted",
                    "(Landroid/content/Context;)Z",
                    &[jni::objects::JValue::Object(activity)],
                ) {
                    out = v.z().unwrap_or(false);
                }
            }
            let _ = env.exception_clear();
        });
        out
    }
    fn alerts_call(method: &str, arg: Option<&str>) {
        let method = method.to_string();
        let arg = arg.map(|a| a.replace('\0', ""));
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.EpisodeAlerts") {
                match &arg {
                    Some(text) => {
                        if let Ok(jt) = env.new_string(text) {
                            let _ = env.call_static_method(
                                &cls,
                                &method,
                                "(Landroid/content/Context;Ljava/lang/String;)V",
                                &[
                                    jni::objects::JValue::Object(activity),
                                    jni::objects::JValue::Object(&jt),
                                ],
                            );
                        }
                    }
                    None => {
                        let _ = env.call_static_method(
                            &cls,
                            &method,
                            "(Landroid/content/Context;)V",
                            &[jni::objects::JValue::Object(activity)],
                        );
                    }
                }
            }
            let _ = env.exception_clear();
        });
    }

    /// (typ, id) from a notification tap, consumed exactly once:
    /// the extras are removed from the intent as they are read, so
    /// the 300ms UI timer can poll without reopening the title.
    pub fn poll_open_request() -> Option<(String, String)> {
        let mut out: Option<(String, String)> = None;
        with_env(|env, activity| {
            let Ok(intent) = env
                .call_method(activity, "getIntent", "()Landroid/content/Intent;", &[])
                .and_then(|v| v.l())
            else {
                return;
            };
            if intent.is_null() {
                return;
            }
            let mut read = |env: &mut jni::JNIEnv, key: &str| -> Option<String> {
                let jk = env.new_string(key).ok()?;
                let obj = env
                    .call_method(
                        &intent,
                        "getStringExtra",
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[jni::objects::JValue::Object(&jk)],
                    )
                    .ok()?
                    .l()
                    .ok()?;
                if obj.is_null() {
                    return None;
                }
                let js = jni::objects::JString::from(obj);
                env.get_string(&js).ok().map(String::from)
            };
            let typ = read(env, "open_typ");
            let id = read(env, "open_id");
            if let (Some(typ), Some(id)) = (typ, id) {
                if !typ.is_empty() && !id.is_empty() {
                    for key in ["open_typ", "open_id"] {
                        if let Ok(jk) = env.new_string(key) {
                            let _ = env.call_method(
                                &intent,
                                "removeExtra",
                                "(Ljava/lang/String;)V",
                                &[jni::objects::JValue::Object(&jk)],
                            );
                        }
                    }
                    out = Some((typ, id));
                }
            }
            let _ = env.exception_clear();
        });
        out
    }

    /// SecureStore (Android Keystore AES/GCM). None on any failure; the
    /// caller must then refuse clear-text storage, never fall back.
    pub fn secure_encrypt(plain: &str) -> Option<String> {
        secure_call("encrypt", plain)
    }
    pub fn secure_decrypt(blob: &str) -> Option<String> {
        secure_call("decrypt", blob)
    }

    fn secure_call(method: &str, arg: &str) -> Option<String> {
        let arg = arg.replace('\0', "");
        let method = method.to_string();
        let mut out: Option<String> = None;
        with_env(|env, activity| {
            // App class: FindClass on an attached worker thread only
            // sees the system loader, so SecureStore was never found
            // from the login pool thread and the session silently
            // never persisted («دون حساب» after a good login).
            if let Some(cls) = app_class(env, activity, "com.halhudhli.falcon.SecureStore") {
                if let Ok(jarg) = env.new_string(&arg) {
                    if let Ok(v) = env.call_static_method(
                        &cls,
                        &method,
                        "(Ljava/lang/String;)Ljava/lang/String;",
                        &[jni::objects::JValue::Object(&jarg)],
                    ) {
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

    /// "abnormal\n<arabic>" / "normal\n<arabic>" from ExitReasons.
    pub fn last_exit() -> Option<String> {
        call_string("com/halhudhli/falcon/ExitReasons", "lastExit", None)
    }

    pub fn copy_text(text: &str) {
        let _ = call_string(
            "com/halhudhli/falcon/ShareUtil",
            "copy",
            Some(("Falcon diagnostics", text)),
        );
    }

    pub fn download(url: &str, title: &str, headers: &str) {
        let _ = call_string(
            "com/halhudhli/falcon/ShareUtil",
            "download",
            Some((url, &format!("{title}\n{headers}"))),
        );
    }

    pub fn share_text(text: &str) {
        let _ = call_string(
            "com/halhudhli/falcon/ShareUtil",
            "share",
            Some(("تقرير تشخيص Falcon", text)),
        );
    }

    fn call_string(
        class: &str,
        method: &str,
        label_text: Option<(&str, &str)>,
    ) -> Option<String> {
        let class = class.to_string();
        let method = method.to_string();
        let label_text = label_text.map(|(a, b)| (a.replace('\0', ""), b.replace('\0', "")));
        let mut out: Option<String> = None;
        with_env(|env, activity| {
            if let Some(cls) = app_class(env, activity, &class.replace('/', ".")) {
                match &label_text {
                    None => {
                        if let Ok(v) = env.call_static_method(
                            &cls,
                            &method,
                            "(Landroid/content/Context;)Ljava/lang/String;",
                            &[jni::objects::JValue::Object(activity)],
                        ) {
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
                    Some((label, text)) => {
                        if let (Ok(jl), Ok(jt)) =
                            (env.new_string(label), env.new_string(text))
                        {
                            let _ = env.call_static_method(
                                &cls,
                                &method,
                                "(Landroid/content/Context;Ljava/lang/String;Ljava/lang/String;)V",
                                &[
                                    jni::objects::JValue::Object(activity),
                                    jni::objects::JValue::Object(&jl),
                                    jni::objects::JValue::Object(&jt),
                                ],
                            );
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        });
        out.filter(|s| !s.is_empty())
    }
}

#[cfg(not(target_os = "android"))]
mod stub {
    pub fn set_player_settings(_json: &str) {}
    pub fn play(_u: &str, _t: &str, _h: &str, _s: &str, _start: f64, _legacy: bool, _meta: &str, _sources: &str) {}
    pub fn home_bg_set_active(_active: bool) {}
    pub fn home_bg_playing() -> bool {
        false
    }
    pub fn alerts_schedule(_plan: &str) {}
    pub fn alerts_cancel() {}
    pub fn alerts_rearm() {}
    pub fn alerts_request_permission() {}
    pub fn alerts_permission() -> bool {
        false
    }
    pub fn poll_open_request() -> Option<(String, String)> {
        None
    }

    // No Android Keystore off-device: encryption honestly unavailable.
    pub fn secure_encrypt(_plain: &str) -> Option<String> {
        None
    }
    pub fn secure_decrypt(_blob: &str) -> Option<String> {
        None
    }
    pub fn last_exit() -> Option<String> {
        None
    }
    pub fn copy_text(_text: &str) {}
    pub fn share_text(_text: &str) {}
    pub fn download(_u: &str, _t: &str, _h: &str) {}
}
