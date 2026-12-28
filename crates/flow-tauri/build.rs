#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

fn main() {
    // `bundle > resources` packs the built web UI, and `tauri_build` copies it at every build: a
    // checkout that has not built the UI yet still compiles with an empty folder, which holds no
    // `index.html` and so is never served.
    let ui = concat!(env!("CARGO_MANIFEST_DIR"), "/../../packages/canvas/dist");
    if let Err(err) = std::fs::create_dir_all(ui) {
        println!("cargo:warning=cannot create {ui}: {err}");
    }
    let bundled_themes = concat!(env!("CARGO_MANIFEST_DIR"), "/bundled-themes");
    if let Err(err) = std::fs::create_dir_all(bundled_themes) {
        println!("cargo:warning=cannot create {bundled_themes}: {err}");
    }
    tauri_build::build();
}
