use std::env;
use std::path::PathBuf;

fn main() {
    // The build script runs on the host, so check the target with the
    // CARGO_CFG_* variables, not with #[cfg].
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    if target_os == "windows" && target_env == "msvc" {
        // Tauri's default common-controls-v6 feature makes muda import
        // TaskDialogIndirect, which only Common Controls 6 has. An executable
        // gets that DLL only if its manifest asks for it. tauri-build puts its
        // manifest into the app binary only, so `cargo test` executables fail
        // to start with STATUS_ENTRYPOINT_NOT_FOUND (0xc0000139). Leave the
        // manifest out of tauri-build's resource and have the linker embed
        // ours into every executable instead, as tauri's own build script
        // does for its tests.
        embed_manifest();
        let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("failed to run tauri-build");
    } else {
        tauri_build::build();
    }
}

/// Embeds windows-app-manifest.xml into every artifact the MSVC linker makes
/// for this package: the app, test and example executables and the cdylib.
fn embed_manifest() {
    let dir = env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set");
    let manifest = PathBuf::from(dir).join("windows-app-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
}
