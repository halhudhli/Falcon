fn main() {
    // Optional build-time keys from CI secrets (Falcon repo secrets:
    // TMDB_API_KEY, FALCON_GEMINI_KEY (or LUXO_GEMINI_KEY), SIMKL_CLIENT_ID, MDBLIST_API_KEY,
    // YOUTUBE_API_KEY — mapped in the workflows).
    // Empty when absent; manual entry in Settings always wins at runtime.
    for name in ["FALCON_TMDB_KEY", "FALCON_GEMINI_KEY", "FALCON_SIMKL_KEY", "FALCON_MDBLIST_KEY", "FALCON_YOUTUBE_KEY"] {
        println!("cargo:rerun-if-env-changed={name}");
        let v = std::env::var(name).unwrap_or_default();
        println!("cargo:rustc-env={name}={v}");
    }
    slint_build::compile("ui/app.slint").expect("slint compile");
}
