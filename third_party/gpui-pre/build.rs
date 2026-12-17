#![allow(clippy::disallowed_methods, reason = "build scripts are exempt")]

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo::rustc-check-cfg=cfg(gles)");

    // Leak detection does bookkeeping on every entity handle, so `test-support`
    // does not enable it: that feature must stay cheap enough to compile into
    // every build. CI sets `GPUI_LEAK_DETECTION`; the `leak-detection` feature
    // turns it on explicitly.
    println!("cargo::rustc-check-cfg=cfg(gpui_leak_detection)");
    println!("cargo::rerun-if-env-changed=GPUI_LEAK_DETECTION");
    let requested_by_environment =
        std::env::var_os("GPUI_LEAK_DETECTION").is_some_and(|value| !value.is_empty());
    if requested_by_environment || std::env::var_os("CARGO_FEATURE_LEAK_DETECTION").is_some() {
        println!("cargo::rustc-cfg=gpui_leak_detection");
    }

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    // Hot reloading is limited to debug builds so the feature can't ship in release binaries,
    // and to the platforms whose patch transport is implemented.
    println!("cargo::rustc-check-cfg=cfg(gpui_hot_reload)");
    if std::env::var_os("CARGO_FEATURE_HOT_RELOAD").is_some()
        && std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some()
        && matches!(target_os.as_str(), "macos" | "linux" | "windows" | "ios")
    {
        println!("cargo::rustc-cfg=gpui_hot_reload");
    }

    if target_os == "windows" {
        #[cfg(feature = "windows-manifest")]
        embed_resource();
    }
}

#[cfg(feature = "windows-manifest")]
fn embed_resource() {
    let mut resource_dir = std::path::PathBuf::from("resources/windows");
    let manifest = resource_dir.join("gpui.manifest.xml");
    let mut rc_file = resource_dir.join("gpui.rc");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rerun-if-changed={}", rc_file.display());
    // RdpGuard: `RDPGUARD_NO_ELEVATE=1` builds an asInvoker copy (dev screenshots, unelevated runs).
    println!("cargo:rerun-if-env-changed=RDPGUARD_NO_ELEVATE");
    if std::env::var_os("RDPGUARD_NO_ELEVATE").is_some() {
        let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("no-elevate");
        std::fs::create_dir_all(&out).unwrap();
        let text = std::fs::read_to_string(&manifest).unwrap().replace("requireAdministrator", "asInvoker");
        std::fs::write(out.join("gpui.manifest.xml"), text).unwrap();
        std::fs::copy(&rc_file, out.join("gpui.rc")).unwrap();
        rc_file = out.join("gpui.rc");
        resource_dir = out;
    }
    embed_resource::compile(rc_file, embed_resource::ParamsIncludeDirs([resource_dir]))
        .manifest_required()
        .unwrap();
}
