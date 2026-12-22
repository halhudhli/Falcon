//! Falcon — rebuild of Mawj + Tuvora functions in Rust + Slint +
//! thin Java + libmpv. No Kotlin written by us. Stage A: account,
//! addons, home, title, sources, safe playback, diagnostics.
//! See docs/ROADMAP.md for phases A-H.

mod alerts;
mod app;
mod bridge;
mod data;
mod net;
mod player_settings;
mod sched;
mod state;
mod store;
mod taste;

/// Shim for std::__ndk1::__hash_memory: a bundled C++ dependency
/// references it, but NDK r28 libc++ does not export it, so dlopen
/// failed before android_main (the original v1 no-launch root cause).
/// FNV-1a is a correct hash for unordered containers.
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

use std::sync::atomic::{AtomicBool, Ordering};

slint::include_modules!();

/// Startup diagnostics to logcat (tag "Falcon") so a launch failure is
/// never silent. Filter: adb logcat -s Falcon
pub fn log_stage(msg: &str) {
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
        let _ = std::fs::write(store::data_dir().join("falcon-crash.txt"), &msg);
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
        // All five identity font pairs (OFL, SHA-256 pinned in CI):
        // Amiri+IBM Plex / Reem Kufi+Tajawal / El Messiri+Almarai /
        // Readex Pro+Rubik / Cairo+Almarai.
        for bytes in [
            include_bytes!("../assets/fonts/Amiri-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/Amiri-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/IBMPlexSansArabic-Regular.ttf").as_slice(),
            include_bytes!("../assets/fonts/IBMPlexSansArabic-Bold.ttf").as_slice(),
            include_bytes!("../assets/fonts/ReemKufi.ttf").as_slice(),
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

fn run_app() {
    register_arabic_fonts();
    let ui = AppWindow::new().expect("AppWindow");
    let st = state::shared();
    app::wire(&ui, &st);
    app::start(&ui, &st);
    log_stage("falcon ui running");
    ui.run().expect("event loop");
}

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: slint::android::AndroidApp) {
    install_panic_hook();
    log_stage("android_main entered (Falcon 2.0 rebuild)");
    *bridge::VM.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(app.vm_as_ptr() as usize);
    *bridge::ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(app.activity_as_ptr() as usize);
    match slint::android::init(app) {
        Ok(()) => log_stage("slint android init ok"),
        Err(e) => {
            log_stage(&format!("slint android init failed: {e:?}"));
            return;
        }
    }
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
