fn main() {
    // No keys are read or baked in at build time (owner decision): TMDB,
    // Gemini, Simkl, MDBList and YouTube keys are entered inside the app
    // only and stored encrypted via Android Keystore (SecureStore.java).
    slint_build::compile("ui/app.slint").expect("slint compile");
}
