fn main() {
    // Optional build-time keys from CI secrets (Falcon repo secrets).
    // Empty when absent; manual entry in Settings always wins at runtime.
    for name in ["FALCON_TMDB_KEY", "FALCON_GEMINI_KEY", "FALCON_TRAKT_KEY", "FALCON_YOUTUBE_KEY"] {
        println!("cargo:rerun-if-env-changed={name}");
        let v = std::env::var(name).unwrap_or_default();
        println!("cargo:rustc-env={name}={v}");
    }
    slint_build::compile("ui/app.slint").expect("slint compile");
}
