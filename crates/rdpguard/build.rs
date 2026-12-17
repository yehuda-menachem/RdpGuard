fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-env-changed=RDPGUARD_NO_ELEVATE");

    // tauri-build links the manifest into EVERY target of this crate, test executables included,
    // and a requireAdministrator test exe can't be started from an unelevated shell (os error 740).
    // `RDPGUARD_NO_ELEVATE=1 cargo test -p rdpguard` drops only the elevation request for such runs.
    // Never set it for a build you ship.
    let mut manifest = include_str!("app.manifest").to_string();
    if std::env::var_os("RDPGUARD_NO_ELEVATE").is_some() {
        manifest = manifest.replace("requireAdministrator", "asInvoker");
    }

    let windows = tauri_build::WindowsAttributes::new().app_manifest(manifest);
    tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
        .expect("tauri-build failed");
}
