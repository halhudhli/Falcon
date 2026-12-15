fn main() {
    // Optional build-time keys from CI secrets (Falcon repo secrets:
    // FALCON_GEMINI_KEY (or LUXO_GEMINI_KEY), SIMKL_CLIENT_ID,
    // FALCON_MDBLIST_KEY (or MDBLIST_API_KEY). TMDB is never baked in:
    // the user adds it inside the app, like Nuvio, so publishing
    // cannot exhaust or lock a shared TMDB account. YOUTUBE_API_KEY too.
    // Empty when absent; manual entry in Settings always wins at runtime.
    for name in ["FALCON_GEMINI_KEY", "FALCON_SIMKL_KEY", "FALCON_MDBLIST_KEY", "FALCON_YOUTUBE_KEY"] {
        println!("cargo:rerun-if-env-changed={name}");
        let v = std::env::var(name).unwrap_or_default();
        println!("cargo:rustc-env={name}={v}");
    }
    slint_build::compile("ui/app.slint").expect("slint compile");
}
